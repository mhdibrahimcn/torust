//! Search sources. OWNER: sources agent.
//!
//! Contract used by ui/ and cli/ (keep these signatures):
//!   - `Source` trait, `registry()`, `search_all()`, `SourceReport`
//!   - `magnet::{parse_input, ParsedMagnet, build_magnet, normalize_info_hash}`
//!   - `torrent_file::{magnet_from_torrent_bytes, read_torrent_link}`
//!
//! Also: `dedupe::{dedupe_results, default_order}`, `resolve_torrent_path`,
//! `registry_by_group`, `get_source`, `indexer_problems`, `cached_search`,
//! `NO_SOURCES` (the registry is empty unless indexers or `builtinIndexers` are set).
pub mod builtins;
pub mod custom;
pub mod dedupe;
pub mod eztv;
pub mod feed;
pub mod magnet;
pub mod net;
pub mod rss;
pub mod torrent_file;
pub mod torrent_path;

pub use dedupe::{dedupe_results, default_order};
pub use feed::FeedReport;
pub use torrent_path::resolve_torrent_path;

use crate::types::{SourceGroup, SourceId, TorrentResult, LINK_KEY};
use async_trait_free::BoxFut;
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

/// Avoid an async-trait dependency: sources return boxed futures.
pub mod async_trait_free {
    pub type BoxFut<'a, T> = std::pin::Pin<Box<dyn std::future::Future<Output = T> + Send + 'a>>;
}

pub trait Source: Send + Sync {
    fn id(&self) -> SourceId;
    fn label(&self) -> String;
    fn groups(&self) -> &[SourceGroup];
    fn homepage(&self) -> String;
    /// False when the feed has no swarm counts (seeders 0 = unknown).
    fn reports_health(&self) -> bool;
    fn search<'a>(&'a self, query: &'a str) -> BoxFut<'a, anyhow::Result<Vec<TorrentResult>>>;
    /// The search plus, for a custom feed, how many rows it read and skipped.
    fn search_with_report<'a>(&'a self, query: &'a str) -> BoxFut<'a, anyhow::Result<(Vec<TorrentResult>, Option<FeedReport>)>> {
        Box::pin(async move { self.search(query).await.map(|r| (r, None)) })
    }
}

type SearchFn = for<'a> fn(&'a str) -> BoxFut<'a, anyhow::Result<Vec<TorrentResult>>>;

/// A built-in source: fixed metadata plus its search function.
pub struct Builtin {
    pub id: &'static str,
    pub label: &'static str,
    pub groups: &'static [SourceGroup],
    pub homepage: &'static str,
    pub reports_health: bool,
    search: SearchFn,
}

impl Source for Builtin {
    fn id(&self) -> SourceId {
        self.id.into()
    }
    fn label(&self) -> String {
        self.label.into()
    }
    fn groups(&self) -> &[SourceGroup] {
        self.groups
    }
    fn homepage(&self) -> String {
        self.homepage.into()
    }
    fn reports_health(&self) -> bool {
        self.reports_health
    }
    fn search<'a>(&'a self, query: &'a str) -> BoxFut<'a, anyhow::Result<Vec<TorrentResult>>> {
        (self.search)(query)
    }
}

use SourceGroup::*;

pub fn built_ins() -> Vec<Arc<dyn Source>> {
    let b = |id, label, groups, homepage, reports_health, search: SearchFn| -> Arc<dyn Source> {
        Arc::new(Builtin { id, label, groups, homepage, reports_health, search })
    };
    vec![
        // WordPress RSS carries no swarm data.
        b("fitgirl", "FitGirl", &[Games], rss::FITGIRL_HOME, false, rss::fitgirl_search),
        b("yts", "YTS", &[Movies], "https://yts.mx", true, builtins::yts_search),
        b("tpb-movies", "TPB", &[Movies], "https://thepiratebay.org", true, builtins::tpb_movies_search),
        b("eztv", "EZTV", &[TV], "https://eztvx.to", true, eztv::eztv_search),
        b("tpb-tv", "TPB", &[TV], "https://thepiratebay.org", true, builtins::tpb_tv_search),
        b("nyaa", "Nyaa", &[Anime], "https://nyaa.si", true, builtins::nyaa_search),
        // The SubsPlease API has no swarm data.
        b("subsplease", "SubsPlease", &[Anime], "https://subsplease.org", false, builtins::subsplease_search),
        b("bittorrented", "BitTorrented", &[Movies, TV], builtins::BITTORRENTED, true, builtins::bittorrented_search),
    ]
}

struct Registry {
    sources: Vec<Arc<dyn Source>>,
    problems: Vec<String>,
}

/// What every front end says when there is nothing to search.
pub const NO_SOURCES: &str = "No search sources are set up. Search uses indexers you add yourself: \
add them under \"indexers\" in config.json (torust help config), or turn the old built-in list back on \
with \"builtinIndexers\": true. Magnets, info hashes, .torrent files and links still work.";

/// The env var that turns the built-in sources on (1) or off (0) over config.json.
pub const BUILTIN_ENV: &str = "TORUST_BUILTIN_INDEXERS";

/// Whether to search the built-in sources: `env` (TORUST_BUILTIN_INDEXERS)
/// wins when it says yes or no; otherwise config.json's `builtinIndexers`.
pub fn builtin_opt_in(env: Option<&str>, config: bool) -> bool {
    match env.map(|v| v.trim().to_ascii_lowercase()).as_deref() {
        Some("1" | "true" | "yes" | "on") => true,
        Some("0" | "false" | "no" | "off") => false,
        _ => config,
    }
}

/// The sources to search: the built-ins only when opted in, then the
/// custom indexers from config.json.
fn build_registry(builtins: bool, custom: custom::ParsedIndexers) -> Registry {
    let mut sources = if builtins { built_ins() } else { Vec::new() };
    sources.extend(custom.sources.into_iter().map(|s| Arc::new(s) as Arc<dyn Source>));
    Registry { sources, problems: custom.problems }
}

fn reg() -> &'static Registry {
    static R: OnceLock<Registry> = OnceLock::new();
    R.get_or_init(|| {
        let env = std::env::var(BUILTIN_ENV).ok();
        let builtins = builtin_opt_in(env.as_deref(), crate::config::load_config().builtin_indexers);
        build_registry(builtins, custom::load_indexers())
    })
}

/// Custom indexers from config.json, after the built-ins when opted in
/// (read once). Empty when none are set up: see `NO_SOURCES`.
pub fn registry() -> Vec<Arc<dyn Source>> {
    reg().sources.clone()
}

/// What config.json's "indexers" had that could not be used (shown once).
pub fn indexer_problems() -> Vec<String> {
    reg().problems.clone()
}

/// getSource: the source with this id, else the first one; None when
/// there are no sources at all.
pub fn get_source(id: &str) -> Option<Arc<dyn Source>> {
    pick_source(&reg().sources, id)
}

fn pick_source(r: &[Arc<dyn Source>], id: &str) -> Option<Arc<dyn Source>> {
    r.iter().find(|s| s.id() == id).or_else(|| r.first()).cloned()
}

/// sourcesByGroup: each group in tab order with its sources; empty groups left out.
pub fn registry_by_group() -> Vec<(SourceGroup, Vec<Arc<dyn Source>>)> {
    group_sources(&registry())
}

fn group_sources(all: &[Arc<dyn Source>]) -> Vec<(SourceGroup, Vec<Arc<dyn Source>>)> {
    SourceGroup::ORDER
        .iter()
        .map(|g| (*g, all.iter().filter(|s| s.groups().contains(g)).cloned().collect::<Vec<_>>()))
        .filter(|(_, v)| !v.is_empty())
        .collect()
}

/// Every source, or those in `group`.
pub fn select_sources(group: Option<SourceGroup>) -> Vec<Arc<dyn Source>> {
    match group {
        None => registry(),
        Some(g) => registry_by_group().into_iter().find(|(x, _)| *x == g).map(|(_, v)| v).unwrap_or_default(),
    }
}

// ---- cache (sources/cache.ts) ---------------------------------------------

const CACHE_TTL: Duration = Duration::from_secs(5 * 60);
const CACHE_MAX: usize = 100;

type CacheEntry = (Instant, u64, Vec<TorrentResult>, Option<FeedReport>);

static CACHE: parking_lot::Mutex<Option<std::collections::HashMap<String, CacheEntry>>> = parking_lot::Mutex::new(None);
static CACHE_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn cache_key(id: &str, query: &str) -> String {
    format!("{id}::{}", query.trim().to_lowercase())
}

/// One source's search through the 5-minute per-query cache (last 100 kept).
pub async fn cached_search(source: &dyn Source, query: &str) -> anyhow::Result<(Vec<TorrentResult>, Option<FeedReport>)> {
    let k = cache_key(&source.id(), query);
    if let Some((at, _, r, rep)) = CACHE.lock().get_or_insert_with(Default::default).get(&k) {
        if at.elapsed() < CACHE_TTL {
            return Ok((r.clone(), *rep));
        }
    }
    let (results, report) = source.search_with_report(query).await?;
    let mut guard = CACHE.lock();
    let map = guard.get_or_insert_with(Default::default);
    let seq = CACHE_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
    map.insert(k, (Instant::now(), seq, results.clone(), report));
    while map.len() > CACHE_MAX {
        let Some(oldest) = map.iter().min_by_key(|(_, e)| e.1).map(|(k, _)| k.clone()) else { break };
        map.remove(&oldest);
    }
    Ok((results, report))
}

// ---- concurrent search -----------------------------------------------------

#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SourceReport {
    pub id: SourceId,
    pub label: String,
    /// "ok" | "error" | "timeout"
    pub code: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub count: usize,
    pub ms: u64,
}

/// One streamed update from a concurrent search.
#[derive(Debug, Clone)]
pub enum SearchEvent {
    Results { source: SourceId, results: Vec<TorrentResult> },
    Done(SourceReport),
    /// Every source has reported.
    Finished,
}

/// One source's answer, with what both the stream and the CLI document need.
struct Attempt {
    id: SourceId,
    label: String,
    results: Vec<TorrentResult>,
    ok: bool,
    timed_out: bool,
    error: Option<String>,
    /// "HTTP 503" / "no response" / "timeout"; None when ok.
    http_code: Option<String>,
    report: Option<FeedReport>,
    ms: u64,
}

fn secs_label(d: Duration) -> String {
    format!("{}", d.as_millis() as f64 / 1000.0)
}

async fn attempt(source: Arc<dyn Source>, query: String, timeout: Duration) -> Attempt {
    let started = Instant::now();
    let out = tokio::time::timeout(timeout, cached_search(source.as_ref(), &query)).await;
    let mut a = Attempt {
        id: source.id(),
        label: source.label(),
        results: Vec::new(),
        ok: false,
        timed_out: false,
        error: None,
        http_code: None,
        report: None,
        ms: started.elapsed().as_millis() as u64,
    };
    match out {
        Ok(Ok((results, report))) => {
            a.ok = true;
            a.results = results;
            a.report = report;
        }
        Ok(Err(e)) => {
            a.error = Some(net::error_message(&e));
            a.http_code = Some(net::error_code(&e));
        }
        Err(_) => {
            a.timed_out = true;
            a.error = Some(format!("timed out after {}s", secs_label(timeout)));
            a.http_code = Some("timeout".into());
        }
    }
    a
}

impl Attempt {
    fn report(&self) -> SourceReport {
        SourceReport {
            id: self.id.clone(),
            label: self.label.clone(),
            code: if self.ok { "ok" } else if self.timed_out { "timeout" } else { "error" }.into(),
            error: self.error.clone(),
            count: self.results.len(),
            ms: self.ms,
        }
    }
}

/// Query every source (optionally only those in `group`) concurrently and
/// stream results as each answers. Uses the per-query cache. Cancel by dropping
/// the receiver. Empty query = browse the curated library (sources' latest).
pub fn search_all(
    query: String,
    group: Option<SourceGroup>,
    timeout: Duration,
) -> tokio::sync::mpsc::UnboundedReceiver<SearchEvent> {
    let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
    let sources = select_sources(group);
    tokio::spawn(async move {
        let mut set = tokio::task::JoinSet::new();
        for s in sources {
            set.spawn(attempt(s, query.clone(), timeout));
        }
        loop {
            tokio::select! {
                // Receiver dropped: dropping the JoinSet aborts every search.
                _ = tx.closed() => return,
                next = set.join_next() => match next {
                    None => {
                        let _ = tx.send(SearchEvent::Finished);
                        return;
                    }
                    Some(Ok(a)) => {
                        let report = a.report();
                        if a.ok && tx.send(SearchEvent::Results { source: a.id.clone(), results: a.results }).is_err() {
                            return;
                        }
                        if tx.send(SearchEvent::Done(report)).is_err() {
                            return;
                        }
                    }
                    Some(Err(_)) => {} // a panicked source task
                }
            }
        }
    });
    rx
}

/// Search `sources` at once and wait for all: the merged, deduplicated
/// results in the default order (a link-only row's key cleared: use its
/// `link`), and each source's report. For callers that want one answer
/// (`torust mcp`), not a stream.
pub async fn search_merged(sources: Vec<Arc<dyn Source>>, query: String, timeout: Duration) -> (Vec<TorrentResult>, Vec<SourceReport>) {
    let attempts = futures::future::join_all(sources.into_iter().map(|s| {
        let q = query.clone();
        tokio::spawn(attempt(s, q, timeout))
    }))
    .await;
    let mut reports = Vec::new();
    let mut collected = Vec::new();
    for a in attempts.into_iter().flatten() {
        reports.push(a.report());
        collected.extend(a.results);
    }
    let mut results = dedupe_results(collected);
    default_order(&mut results);
    for r in &mut results {
        if r.info_hash.starts_with(LINK_KEY) {
            r.info_hash.clear();
        }
    }
    (results, reports)
}

// ---- `torust search` (cli/search.ts) ----------------------------------------

#[derive(serde::Serialize)]
struct Outcome {
    ok: bool,
    count: usize,
    error: Option<String>,
    code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    read: Option<usize>,
    #[serde(skip_serializing_if = "Option::is_none")]
    skipped: Option<usize>,
}

/// Source outcomes keyed by id, in selection order.
struct Outcomes(Vec<(SourceId, Outcome)>);

impl serde::Serialize for Outcomes {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        use serde::ser::SerializeMap;
        let mut m = s.serialize_map(Some(self.0.len()))?;
        for (k, v) in &self.0 {
            m.serialize_entry(k, v)?;
        }
        m.end()
    }
}

#[derive(serde::Serialize)]
struct SearchDocument {
    query: String,
    category: String,
    count: usize,
    sources: Outcomes,
    results: Vec<TorrentResult>,
}

/// runSearch: the document and exit code (1 only when no source answered).
async fn run_search(query: String, group: Option<SourceGroup>, timeout: Duration) -> (SearchDocument, i32) {
    run_search_with(select_sources(group), query, group, timeout).await
}

async fn run_search_with(sources: Vec<Arc<dyn Source>>, query: String, group: Option<SourceGroup>, timeout: Duration) -> (SearchDocument, i32) {
    let attempts = futures::future::join_all(sources.into_iter().map(|s| {
        let q = query.clone();
        // Spawned so sources parse in parallel; a panic reads as no answer.
        let id = s.id();
        let label = s.label();
        async move {
            tokio::spawn(attempt(s, q, timeout)).await.unwrap_or_else(|_| Attempt {
                id,
                label,
                results: Vec::new(),
                ok: false,
                timed_out: false,
                error: Some("the source failed".into()),
                http_code: Some("no response".into()),
                report: None,
                ms: 0,
            })
        }
    }))
    .await;

    let mut outcomes = Vec::new();
    let mut collected = Vec::new();
    let mut any_ok = false;
    for a in attempts {
        any_ok |= a.ok;
        outcomes.push((
            a.id.clone(),
            Outcome {
                ok: a.ok,
                count: a.results.len(),
                error: a.error.clone(),
                code: a.http_code.clone(),
                read: a.report.map(|r| r.read),
                skipped: a.report.map(|r| r.skipped),
            },
        ));
        collected.extend(a.results);
    }
    let mut results = dedupe_results(collected);
    default_order(&mut results);
    // A link-only row's key is torust's own: printed empty, after the merge.
    for r in &mut results {
        if r.info_hash.starts_with(LINK_KEY) {
            r.info_hash.clear();
        }
    }
    let category = group.map(|g| g.label().to_ascii_lowercase()).unwrap_or_else(|| "all".into());
    let doc = SearchDocument { query, category, count: results.len(), sources: Outcomes(outcomes), results };
    (doc, if any_ok { 0 } else { 1 })
}

/// `torust search` — print one JSON document (same shape as the TS version:
/// merged/deduped results + per-source reports under "sources"). Returns the
/// process exit code (1 only when no source answered).
pub async fn run_search_cli(query: String, group: Option<SourceGroup>, timeout: Duration) -> anyhow::Result<i32> {
    // On stderr, so stdout stays the one JSON document.
    for problem in indexer_problems() {
        eprintln!("torust: config.json: {problem}");
    }
    if registry().is_empty() {
        eprintln!("torust: {NO_SOURCES}");
    }
    let (doc, code) = run_search(query, group, timeout).await;
    use std::io::Write;
    let mut out = std::io::stdout().lock();
    serde_json::to_writer(&mut out, &doc)?;
    out.write_all(b"\n")?;
    out.flush()?;
    Ok(code)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn no_custom() -> custom::ParsedIndexers {
        custom::ParsedIndexers::default()
    }

    fn one_custom() -> custom::ParsedIndexers {
        custom::parse_indexers(&serde_json::json!([{"name": "mine", "url": "https://host/rss?q={query}", "categories": ["movies"]}]))
    }

    fn ids(r: &Registry) -> Vec<String> {
        r.sources.iter().map(|s| s.id()).collect()
    }

    #[test]
    fn registry_shape() {
        let ids: Vec<String> = built_ins().iter().map(|s| s.id()).collect();
        assert_eq!(ids, ["fitgirl", "yts", "tpb-movies", "eztv", "tpb-tv", "nyaa", "subsplease", "bittorrented"]);
        // Opted in, the built-ins lead and keep their tab order.
        let groups = group_sources(&build_registry(true, no_custom()).sources);
        let movies = groups.iter().find(|(g, _)| *g == Movies).unwrap();
        assert_eq!(movies.1.iter().map(|s| s.id()).take(3).collect::<Vec<_>>(), ["yts", "tpb-movies", "bittorrented"]);
        assert_eq!(secs_label(Duration::from_millis(45_000)), "45");
        assert_eq!(secs_label(Duration::from_millis(2_500)), "2.5");
    }

    #[test]
    fn builtins_off_by_default() {
        assert!(!builtin_opt_in(None, false));
        assert!(!crate::config::Config::default().builtin_indexers);
        assert_eq!(ids(&build_registry(builtin_opt_in(None, false), one_custom())), ["custom:mine"]);
        assert!(build_registry(builtin_opt_in(None, false), no_custom()).sources.is_empty());
    }

    #[test]
    fn builtins_opt_in_by_config() {
        assert!(builtin_opt_in(None, true));
        let r = build_registry(builtin_opt_in(None, true), one_custom());
        let all = ids(&r);
        assert_eq!(all.len(), built_ins().len() + 1);
        assert_eq!(all[0], "fitgirl");
        assert_eq!(all.last().unwrap(), "custom:mine", "custom indexers come after the built-ins");
    }

    #[test]
    fn builtins_env_wins_both_ways() {
        for on in ["1", "true", "TRUE", " yes ", "on"] {
            assert!(builtin_opt_in(Some(on), false), "{on:?} turns them on over config");
        }
        for off in ["0", "false", "False", "no", "off"] {
            assert!(!builtin_opt_in(Some(off), true), "{off:?} turns them off over config");
        }
        // Set but saying neither: config decides.
        assert!(builtin_opt_in(Some(""), true));
        assert!(!builtin_opt_in(Some("maybe"), false));
        assert_eq!(ids(&build_registry(builtin_opt_in(Some("0"), true), one_custom())), ["custom:mine"]);
        assert_eq!(build_registry(builtin_opt_in(Some("1"), false), no_custom()).sources.len(), built_ins().len());
    }

    #[test]
    fn empty_registry_is_handled() {
        let r = build_registry(false, no_custom());
        assert!(r.sources.is_empty());
        assert!(pick_source(&r.sources, "yts").is_none(), "no panic and no source");
        assert!(group_sources(&r.sources).is_empty());
        let one = build_registry(false, one_custom());
        assert_eq!(pick_source(&one.sources, "custom:mine").unwrap().id(), "custom:mine");
        assert_eq!(pick_source(&one.sources, "yts").unwrap().id(), "custom:mine", "unknown id falls back to the first");
        assert!(NO_SOURCES.contains("torust help config") && NO_SOURCES.contains("\"builtinIndexers\": true"));
    }

    #[tokio::test]
    async fn search_with_no_sources_finishes() {
        let (doc, code) = run_search_with(Vec::new(), "x".into(), None, Duration::from_secs(1)).await;
        assert_eq!(doc.count, 0);
        assert!(doc.sources.0.is_empty());
        assert_eq!(code, 1, "no source answered");
        let (results, reports) = search_merged(Vec::new(), "x".into(), Duration::from_secs(1)).await;
        assert!(results.is_empty() && reports.is_empty());
    }

    #[test]
    fn document_shape() {
        let doc = SearchDocument {
            query: "q".into(),
            category: "all".into(),
            count: 0,
            sources: Outcomes(vec![
                ("yts".into(), Outcome { ok: true, count: 0, error: None, code: None, read: None, skipped: None }),
                ("custom:x".into(), Outcome { ok: false, count: 0, error: Some("x".into()), code: Some("HTTP 503".into()), read: Some(2), skipped: Some(1) }),
            ]),
            results: vec![],
        };
        assert_eq!(
            serde_json::to_string(&doc).unwrap(),
            r#"{"query":"q","category":"all","count":0,"sources":{"yts":{"ok":true,"count":0,"error":null,"code":null},"custom:x":{"ok":false,"count":0,"error":"x","code":"HTTP 503","read":2,"skipped":1}},"results":[]}"#
        );
    }

    /// Hits the network: `cargo test sources::tests::live -- --ignored --nocapture`.
    #[tokio::test]
    #[ignore]
    async fn live() {
        for q in ["ubuntu", "", "one piece", "elden ring"] {
            let mut rx = search_all(q.to_string(), None, Duration::from_secs(45));
            while let Some(ev) = rx.recv().await {
                match ev {
                    SearchEvent::Done(r) => println!("{q:>12} | {:<14} {:<8} {:>4} rows {:>6}ms {}", r.id, r.code, r.count, r.ms, r.error.unwrap_or_default()),
                    SearchEvent::Finished => break,
                    SearchEvent::Results { .. } => {}
                }
            }
        }
    }
}
