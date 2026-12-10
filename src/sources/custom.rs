//! Port of config/indexers.ts: the user's own indexers under "indexers" in
//! config.json, each becoming a feed source. An unusable entry is left out and
//! explained by name or position only (the URL can hold a key).
use super::feed::{FeedSource, QUERY_SLOT};
use crate::types::{SourceGroup, CUSTOM_SOURCE_PREFIX};
use crate::util::format::{clean_text, truncate};
use serde_json::Value;

#[derive(Default)]
pub struct ParsedIndexers {
    pub sources: Vec<FeedSource>,
    pub problems: Vec<String>,
}

fn slug_of(name: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for c in name.to_lowercase().chars() {
        if c.is_ascii_lowercase() || c.is_ascii_digit() {
            out.push(c);
            dash = false;
        } else if !dash {
            out.push('-');
            dash = true;
        }
    }
    out.trim_matches('-').to_string()
}

fn categories_of(raw: Option<&Value>) -> Result<Vec<SourceGroup>, String> {
    let Some(raw) = raw else { return Ok(Vec::new()) };
    let Value::Array(items) = raw else { return Err("\"categories\" must be a list".into()) };
    let mut groups = Vec::new();
    for c in items {
        let g = c.as_str().and_then(|s| SourceGroup::from_category(s.trim()));
        let Some(g) = g else {
            return Err(format!("unknown category {} (games, movies, tv, anime)", serde_json::to_string(c).unwrap_or_default()));
        };
        if !groups.contains(&g) {
            groups.push(g);
        }
    }
    Ok(groups)
}

/// parseIndexers. `raw` is the "indexers" value (Null = absent).
pub fn parse_indexers(raw: &Value) -> ParsedIndexers {
    let mut out = ParsedIndexers::default();
    if raw.is_null() {
        return out;
    }
    let Value::Array(entries) = raw else {
        out.problems.push("\"indexers\" must be a list".into());
        return out;
    };
    let mut taken: Vec<String> = Vec::new();
    for (i, entry) in entries.iter().enumerate() {
        let name = match entry.get("name") {
            Some(Value::String(s)) => clean_text(s),
            _ => String::new(),
        };
        let slug = slug_of(&name);
        let who = if slug.is_empty() { format!("indexer #{}", i + 1) } else { format!("indexer \"{}\"", truncate(&name, 24)) };
        let mut skip = |reason: &str| out.problems.push(format!("{who} skipped: {reason}"));
        if slug.is_empty() {
            skip("it needs a \"name\" with a letter or digit in it");
            continue;
        }
        if taken.contains(&slug) {
            skip("its name is already used above");
            continue;
        }
        let url = match entry.get("url") {
            Some(Value::String(u)) => u.clone(),
            _ => String::new(),
        };
        let lower = url.to_ascii_lowercase();
        let parsed = url::Url::parse(&url);
        if !(lower.starts_with("http://") || lower.starts_with("https://")) || parsed.is_err() {
            skip("it needs a \"url\" starting with http:// or https://");
            continue;
        }
        if !url.contains(QUERY_SLOT) {
            skip(&format!("its url has no {QUERY_SLOT}"));
            continue;
        }
        let at = parsed.unwrap();
        if !at.username().is_empty() || at.password().is_some() {
            skip("its url carries a login (user:pass@), which torlink does not send");
            continue;
        }
        let groups = match categories_of(entry.get("categories")) {
            Ok(g) => g,
            Err(reason) => {
                skip(&reason);
                continue;
            }
        };
        taken.push(slug.clone());
        out.sources.push(FeedSource { id: format!("{CUSTOM_SOURCE_PREFIX}{slug}"), label: name, url, groups });
    }
    out
}

/// applyIndexers: read config.json's indexers. Returns the sources and what had
/// to be left out.
pub fn load_indexers() -> ParsedIndexers {
    let Ok(bytes) = std::fs::read(crate::config::config_file()) else { return ParsedIndexers::default() };
    let text = crate::config::decode_text(&bytes);
    match serde_json::from_str::<Value>(&text) {
        Ok(v) => parse_indexers(v.get("indexers").unwrap_or(&Value::Null)),
        Err(_) => ParsedIndexers {
            sources: Vec::new(),
            problems: vec!["the file is not valid JSON, so nothing in it was read".into()],
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sources::Source;
    use serde_json::json;

    #[test]
    fn parses_and_explains() {
        let p = parse_indexers(&json!([
            {"name": "My Index!", "url": "https://host/search?q={query}&key=k", "categories": ["movies", "TV", "movies"]},
            {"name": "my index", "url": "https://host/x?q={query}"},
            {"name": "nourl"},
            {"name": "noslot", "url": "https://host/x"},
            {"name": "login", "url": "https://u:p@host/x?q={query}"},
            {"name": "badcat", "url": "https://host/x?q={query}", "categories": ["music"]},
            {"url": "https://host/x?q={query}"},
            {"name": "!!!", "url": "https://host/x?q={query}"}
        ]));
        assert_eq!(p.sources.len(), 1);
        assert_eq!(p.sources[0].id(), "custom:my-index");
        assert_eq!(p.sources[0].groups, vec![SourceGroup::Movies, SourceGroup::TV]);
        assert_eq!(p.sources[0].homepage(), "https://host");
        // An empty-string name would read as "Untitled" (cleanText), as in the TS.
        assert_eq!(parse_indexers(&json!([{"name": "", "url": "https://h/?q={query}"}])).sources[0].id(), "custom:untitled");
        assert_eq!(
            p.problems,
            vec![
                "indexer \"my index\" skipped: its name is already used above",
                "indexer \"nourl\" skipped: it needs a \"url\" starting with http:// or https://",
                "indexer \"noslot\" skipped: its url has no {query}",
                "indexer \"login\" skipped: its url carries a login (user:pass@), which torlink does not send",
                "indexer \"badcat\" skipped: unknown category \"music\" (games, movies, tv, anime)",
                "indexer #7 skipped: it needs a \"name\" with a letter or digit in it",
                "indexer #8 skipped: it needs a \"name\" with a letter or digit in it",
            ]
        );
        assert_eq!(parse_indexers(&json!({})).problems, vec!["\"indexers\" must be a list"]);
    }
}
