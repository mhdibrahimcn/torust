//! Result filtering, sorting and cursor movement (ports ui/filter.ts,
//! ui/sort.ts, ui/move.ts).
use crate::types::TorrentResult;
use std::cmp::Ordering;

pub fn filter_results(
    list: &[TorrentResult],
    hide_dead: bool,
    text_filter: &str,
    reports_health: impl Fn(&str) -> bool,
) -> Vec<TorrentResult> {
    let mut out: Vec<TorrentResult> = list
        .iter()
        .filter(|r| !hide_dead || r.seeders > 0 || !r.health_known.unwrap_or_else(|| reports_health(&r.source)))
        .cloned()
        .collect();
    let text = text_filter.trim().to_lowercase();
    if text.is_empty() {
        return out;
    }
    let tokens: Vec<&str> = text.split_whitespace().collect();
    let joined = tokens.join(" ");
    let mut scored: Vec<(usize, TorrentResult)> = out
        .drain(..)
        .filter_map(|r| {
            let name = r.name.to_lowercase();
            if !tokens.iter().all(|t| name.contains(t)) {
                return None;
            }
            let mut score = 10;
            if name.contains(&joined) {
                score += 50;
            } else {
                let mut last: Option<usize> = None;
                let mut in_order = true;
                for t in &tokens {
                    let from = last.map(|l| l + 1).unwrap_or(0);
                    match name.get(from..).and_then(|s| s.find(t)) {
                        Some(i) => last = Some(from + i),
                        None => {
                            in_order = false;
                            break;
                        }
                    }
                }
                if in_order {
                    score += 20;
                }
            }
            Some((score, r))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0));
    scored.into_iter().map(|(_, r)| r).collect()
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SortField {
    Size,
    Seeders,
    Source,
    Added,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    None,
    By(SortField, bool), // bool = ascending
}

pub const SORT_CYCLE: [Sort; 9] = [
    Sort::None,
    Sort::By(SortField::Size, true),
    Sort::By(SortField::Size, false),
    Sort::By(SortField::Seeders, true),
    Sort::By(SortField::Seeders, false),
    Sort::By(SortField::Source, true),
    Sort::By(SortField::Source, false),
    Sort::By(SortField::Added, true),
    Sort::By(SortField::Added, false),
];

pub fn next_sort(cur: Sort) -> Sort {
    let i = SORT_CYCLE.iter().position(|s| *s == cur).unwrap_or(0);
    SORT_CYCLE[(i + 1) % SORT_CYCLE.len()]
}

pub fn sort_arrow(asc: bool) -> &'static str {
    if asc { "▴" } else { "▾" }
}

pub fn sort_label(s: Sort) -> String {
    match s {
        Sort::None => "default".into(),
        Sort::By(f, asc) => {
            let n = match f {
                SortField::Size => "size",
                SortField::Seeders => "seeders",
                SortField::Source => "source",
                SortField::Added => "added",
            };
            format!("{n} {}", sort_arrow(asc))
        }
    }
}

/// Healthiest first, newest breaks ties.
pub fn default_order(list: &mut [TorrentResult]) {
    list.sort_by(|a, b| b.seeders.cmp(&a.seeders).then_with(|| b.added.unwrap_or(0).cmp(&a.added.unwrap_or(0))));
}

pub fn sort_results(mut list: Vec<TorrentResult>, sort: Sort) -> Vec<TorrentResult> {
    let Sort::By(field, asc) = sort else { return list };
    let dir = |o: Ordering| if asc { o } else { o.reverse() };
    list.sort_by(|a, b| match field {
        SortField::Size => dir(a.size_bytes.cmp(&b.size_bytes)).then(b.seeders.cmp(&a.seeders)),
        SortField::Seeders => dir(a.seeders.cmp(&b.seeders)).then(b.added.unwrap_or(0).cmp(&a.added.unwrap_or(0))),
        SortField::Source => dir(a.source.cmp(&b.source)).then(b.seeders.cmp(&a.seeders)),
        SortField::Added => dir(a.added.unwrap_or(0).cmp(&b.added.unwrap_or(0))).then(b.seeders.cmp(&a.seeders)),
    });
    list
}

/// Cursor after the list changes under it: follow the selected row by hash.
pub fn stick_cursor(results: &[TorrentResult], selected: Option<&str>, cursor: usize) -> usize {
    let Some(sel) = selected else { return 0 };
    if let Some(i) = results.iter().position(|r| r.info_hash == sel) {
        return i;
    }
    cursor.min(results.len().saturating_sub(1))
}

pub fn wrap_step(current: usize, delta: i64, len: usize) -> usize {
    if len == 0 {
        return 0;
    }
    let l = len as i64;
    (((current as i64 + delta) % l + l) % l) as usize
}

pub fn window_start(cursor: usize, total: usize, height: usize) -> usize {
    if total <= height {
        return 0;
    }
    let half = height / 2;
    (cursor as i64 - half as i64).clamp(0, (total - height) as i64) as usize
}

pub fn results_panel_outer(list_rows: u16, search_h: u16) -> u16 {
    (list_rows as i32 - search_h as i32 - 2).max(5) as u16
}

#[cfg(test)]
mod tests {
    use super::*;
    fn r(h: &str, name: &str, seeders: u32, size: u64) -> TorrentResult {
        TorrentResult { info_hash: h.into(), name: name.into(), seeders, size_bytes: size, source: "yts".into(), ..Default::default() }
    }
    #[test]
    fn filtering_and_sorting() {
        let list = vec![r("a", "Big Movie 2020", 0, 5), r("b", "movie big", 3, 9), r("c", "Other", 1, 1)];
        let f = filter_results(&list, false, "big movie", |_| true);
        assert_eq!(f.iter().map(|x| x.info_hash.as_str()).collect::<Vec<_>>(), vec!["a", "b"]);
        let alive = filter_results(&list, true, "", |_| true);
        assert_eq!(alive.len(), 2);
        let unknown = filter_results(&list, true, "", |_| false);
        assert_eq!(unknown.len(), 3);
        let s = sort_results(list.clone(), Sort::By(SortField::Size, false));
        assert_eq!(s[0].info_hash, "b");
        assert_eq!(next_sort(Sort::None), Sort::By(SortField::Size, true));
        assert_eq!(next_sort(Sort::By(SortField::Added, false)), Sort::None);
        assert_eq!(stick_cursor(&s, Some("c"), 0), 2);
        assert_eq!(stick_cursor(&s, None, 2), 0);
        assert_eq!(wrap_step(0, -1, 3), 2);
        assert_eq!(window_start(10, 20, 6), 7);
    }
}
