//! Search sources. OWNER: sources agent.
//!
//! Contract used by ui/ and cli/ (keep these signatures):
//!   - `Source` trait, `registry()`, `search_all()`, `SourceReport`
//!   - `magnet::{parse_input, ParsedMagnet, build_magnet, normalize_info_hash}`
//!   - `torrent_file::{magnet_from_torrent_bytes, read_torrent_link}`
pub mod magnet;
pub mod torrent_file;

use crate::types::{SourceGroup, SourceId, TorrentResult};
use async_trait_free::BoxFut;
use std::sync::Arc;
use std::time::Duration;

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
}

/// Built-ins followed by custom indexers from config.json.
pub fn registry() -> Vec<Arc<dyn Source>> {
    todo!("sources agent")
}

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

/// Query every source (optionally only those in `group`) concurrently and
/// stream results as each answers. Uses the per-query cache. Cancel by dropping
/// the receiver. Empty query = browse the curated library (sources' latest).
pub fn search_all(
    query: String,
    group: Option<SourceGroup>,
    timeout: Duration,
) -> tokio::sync::mpsc::UnboundedReceiver<SearchEvent> {
    let _ = (query, group, timeout);
    todo!("sources agent")
}

/// `torlnk search` — print one JSON document (same shape as the TS version:
/// merged/deduped results + per-source reports under "sources"). Returns the
/// process exit code (1 only when no source answered).
pub async fn run_search_cli(query: String, group: Option<SourceGroup>, timeout: Duration) -> anyhow::Result<i32> {
    let _ = (query, group, timeout);
    todo!("sources agent")
}
