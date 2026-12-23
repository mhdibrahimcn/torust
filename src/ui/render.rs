//! Drawing. Pure function of `App` onto a ratatui buffer; mirrors the Ink
//! layout of App.tsx and its components cell for cell where practical.
use super::keymap::{footer_hints, key_w, pick_layout, COL_GAP, FRAME, HELP_GROUPS};
use super::list::{sort_arrow, window_start, Sort, SortField};
use super::state::*;
use super::text_field::TextField;
use super::theme::{self, icon, *};
use crate::config::Corners;
use crate::types::*;
use crate::util::format::{
    clean_text, format_bytes, format_bytes_per_sec, format_count, format_eta_short, format_relative, strip_control,
    truncate,
};
use ratatui::buffer::Buffer;
use ratatui::layout::Rect;
use ratatui::style::{Color, Modifier, Style};
use ratatui::Frame;
use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

// ---- low-level text helpers ------------------------------------------------

pub fn sw(s: &str) -> usize {
    UnicodeWidthStr::width(s)
}

/// Cut to `max` columns, ending in "…" when cut.
pub fn fit(s: &str, max: usize) -> String {
    if sw(s) <= max {
        return s.to_string();
    }
    if max == 0 {
        return String::new();
    }
    let mut out = String::new();
    let mut w = 0;
    for c in s.chars() {
        let cw = c.width().unwrap_or(0);
        if w + cw > max - 1 {
            break;
        }
        out.push(c);
        w += cw;
    }
    out.push('…');
    out
}

/// Write `text` at (x,y), at most `max` columns, clipped to the buffer.
/// Returns columns written.
fn put(buf: &mut Buffer, x: u16, y: u16, max: usize, text: &str, style: Style) -> u16 {
    let a = buf.area;
    if y < a.top() || y >= a.bottom() || x >= a.right() || max == 0 {
        return 0;
    }
    let room = max.min((a.right() - x) as usize);
    let t = fit(text, room);
    let (nx, _) = buf.set_stringn(x, y, &t, room, style);
    nx - x
}

fn put_right(buf: &mut Buffer, x: u16, y: u16, w: usize, text: &str, style: Style) {
    let t = fit(text, w);
    let pad = w.saturating_sub(sw(&t));
    put(buf, x + pad as u16, y, w - pad, &t, style);
}

/// A run of styled spans on one row; stops at `max` columns.
fn spans(buf: &mut Buffer, x: u16, y: u16, max: usize, parts: &[(&str, Style)]) -> u16 {
    let mut used = 0usize;
    for (t, s) in parts {
        if used >= max {
            break;
        }
        let rest = max - used;
        // Let only the last visible piece carry the ellipsis.
        let n = put(buf, x + used as u16, y, rest, t, *s);
        used += n as usize;
    }
    used as u16
}

fn row_style(here: bool, color: Option<Color>) -> Style {
    let mut s = Style::default();
    if let Some(c) = color {
        s = s.fg(c);
    }
    if here {
        s.add_modifier(Modifier::BOLD)
    } else {
        s.add_modifier(Modifier::DIM)
    }
}

fn corners(square: bool) -> [&'static str; 4] {
    if square { ["┌", "┐", "└", "┘"] } else { ["╭", "╮", "╰", "╯"] }
}

/// Titled box (components/Panel.tsx). `h` is the Ink height: the box below
/// the title row, bottom border included. Returns the inner content rect.
fn panel(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, title: &str, count: Option<&str>, focused: bool, square: bool) -> Rect {
    let w = w.max(10);
    let color = if focused { ACCENT } else { RULE };
    let st = fg(color);
    let [tl, tr, bl, br] = corners(square);
    let mut cap = title.to_string();
    if let Some(f) = cap.get(0..1) {
        cap = f.to_uppercase() + &cap[1..];
    }
    let label = match count {
        Some(c) => format!("{cap} {c}"),
        None => cap,
    };
    let fill = (w as i32 - 5 - sw(&label) as i32).max(0) as usize;
    let mut cx = x;
    cx += put(buf, cx, y, w as usize, &format!("{tl}─ "), st);
    cx += put(buf, cx, y, (w - (cx - x)) as usize, &label, bold(st));
    put(buf, cx, y, (x + w).saturating_sub(cx) as usize, &format!(" {}{tr}", "─".repeat(fill)), st);
    for r in 1..h {
        put(buf, x, y + r, 1, "│", st);
        put(buf, x + w - 1, y + r, 1, "│", st);
    }
    put(buf, x, y + h, w as usize, &format!("{bl}{}{br}", "─".repeat(w as usize - 2)), st);
    Rect::new(x + 2, y + 1, w.saturating_sub(4), h.saturating_sub(1))
}

fn rule(buf: &mut Buffer, x: u16, y: u16, w: u16) {
    put(buf, x, y, w as usize, &"─".repeat(w.max(1) as usize), fg(RULE));
}

fn spinner_frame(app: &App) -> &'static str {
    SPINNER[((app.tick / 2) % SPINNER.len() as u64) as usize]
}

fn draw_field(buf: &mut Buffer, x: u16, y: u16, w: u16, field: &TextField, placeholder: &str) {
    let w = w as usize;
    if field.is_empty() {
        let mut ch = placeholder.chars();
        if let Some(first) = ch.next() {
            let n = put(buf, x, y, w, &first.to_string(), Style::default().add_modifier(Modifier::REVERSED));
            put(buf, x + n, y, w.saturating_sub(n as usize), ch.as_str(), dim());
        } else {
            put(buf, x, y, w, " ", Style::default().add_modifier(Modifier::REVERSED));
        }
        return;
    }
    let (before, at, after) = field.view(w);
    let mut cx = x;
    cx += put(buf, cx, y, w, &before, Style::default());
    let at_s = at.map(|c| c.to_string()).unwrap_or_else(|| " ".into());
    cx += put(buf, cx, y, (x as usize + w).saturating_sub(cx as usize), &at_s, Style::default().add_modifier(Modifier::REVERSED));
    put(buf, cx, y, (x as usize + w).saturating_sub(cx as usize), &after, Style::default());
}

/// components/SearchBar.tsx: a 3-row panel with a pointer + field.
fn search_bar(buf: &mut Buffer, x: u16, y: u16, w: u16, value: &str, field: Option<&TextField>, placeholder: &str, square: bool) {
    let inner = panel(buf, x, y, w, 2, "search", None, field.is_some(), square);
    put(buf, inner.x, inner.y, 2, &format!("{} ", icon::POINTER), fg(ACCENT));
    let fw = inner.width.saturating_sub(2);
    match field {
        Some(f) => draw_field(buf, inner.x + 2, inner.y, (w as i32 - 6).max(1) as u16, f, placeholder),
        None if !value.is_empty() => {
            put(buf, inner.x + 2, inner.y, fw as usize, value, Style::default());
        }
        None => {
            put(buf, inner.x + 2, inner.y, fw as usize, placeholder, dim());
        }
    }
}

fn draw_logo(buf: &mut Buffer, x: u16, y: u16) {
    for (row, line) in LOGO_LINES.iter().enumerate() {
        let chars: Vec<char> = line.chars().collect();
        for (i, ch) in chars.iter().enumerate() {
            if *ch == ' ' {
                continue;
            }
            let c = logo_color(row, i, chars.len());
            put(buf, x + i as u16, y + row as u16, 1, &ch.to_string(), bold(fg(c)));
        }
    }
}

// ---- top level ---------------------------------------------------------------

pub fn draw(app: &App, frame: &mut Frame) {
    let area = frame.area();
    draw_buf(app, frame.buffer_mut(), area);
}

pub fn draw_buf(app: &App, buf: &mut Buffer, area: Rect) {
    if area.width < 10 || area.height < 4 {
        return;
    }
    match app.view {
        View::Splash => splash(app, buf, area),
        View::Browser => browser(app, buf, area),
    }
}

fn square(app: &App) -> bool {
    app.config.corners == Corners::Square
}

fn splash(app: &App, buf: &mut Buffer, area: Rect) {
    let cols = area.width;
    let show_logo = cols >= logo_width() + 2;
    let logo_h = if show_logo { 3 } else { 1 };
    let recovered = u16::from(app.recovered);
    let total = recovered + logo_h + 2 + 1 + 1 + 1 + 3 + 1 + 1;
    let avail = area.height.saturating_sub(1);
    let mut y = area.y + avail.saturating_sub(total) / 2;
    let center = |w: u16| area.x + cols.saturating_sub(w) / 2;
    if app.recovered {
        let t = crate::i18n::tr("↻ recovered from a crashed start · downloads paused");
        put(buf, center(sw(t) as u16), y, cols as usize, t, dim());
        y += 1;
    }
    if show_logo {
        draw_logo(buf, center(logo_width()), y);
    } else {
        put(buf, center(7), y, 7, "torust", bold(fg(ACCENT)));
    }
    y += logo_h + 2;
    let tag = crate::i18n::tr("A curated, terminal-native torrent downloader.");
    put(buf, center(sw(tag) as u16), y, cols as usize, tag, fg(TEXT));
    y += 1;
    let groups: Vec<String> = SourceGroup::ORDER
        .iter()
        .filter(|g| app.sources.is_empty() || app.sources.iter().any(|s| s.groups.contains(g)))
        .map(|g| g.label().to_lowercase())
        .collect();
    let cats = groups.join(&format!("  {}  ", icon::DOT));
    put(buf, center(sw(&cats) as u16), y, cols as usize, &cats, dim());
    y += 2;
    let bar_w = (cols as i32 - 6).min(62).max(24) as u16;
    search_bar(buf, center(bar_w), y, bar_w, "", Some(&app.splash_field), crate::i18n::tr(PLACEHOLDER), square(app));
    y += 4;
    let sep = format!("  {}  ", icon::DOT);
    let parts: Vec<(&str, Style)> = vec![
        ("↵", fg(ALT)),
        (crate::i18n::tr(" search"), dim()),
        (&sep, dim()),
        ("⇥", fg(ALT)),
        (crate::i18n::tr(" browse"), dim()),
        (&sep, dim()),
        ("^c", fg(ALT)),
        (crate::i18n::tr(" quit"), dim()),
    ];
    let w: usize = parts.iter().map(|(t, _)| sw(t)).sum();
    spans(buf, center(w as u16), y, cols as usize, &parts);
}

fn browser(app: &App, buf: &mut Buffer, area: Rect) {
    let x0 = area.x + 1;
    let inner_w = area.width.saturating_sub(2);
    let mut y = area.y;
    // Header: logo, notice to the right.
    draw_logo(buf, x0, y);
    if let Some(n) = &app.notice {
        let room = (inner_w as i32 - logo_width() as i32 - 2).max(0) as usize;
        let t = fit(n, room);
        let tx = x0 + inner_w - sw(&t) as u16;
        put(buf, tx, y, room, &t, fg(GOOD));
    }
    y += 3;
    if !app.compact() {
        rule(buf, x0, y, (area.width as i32 - 2).max(10) as u16);
        y += 1;
    }
    let sq = square(app);
    if app.help {
        help_overlay(app, buf, x0, y + 1, area);
        return;
    }
    if let Some(p) = &app.prompt {
        prompt(app, p, buf, x0, y + 1, area.width, sq);
        return;
    }
    if !app.compact() {
        y += 1;
    }
    let body_h = app.body_h();
    sidebar(app, buf, x0, y);
    let cx = x0 + RAIL_WIDTH + 1;
    match app.section {
        Section::Downloads => downloads(app, buf, cx, y, sq),
        Section::Seeding => seeding(app, buf, cx, y, sq),
        _ => results(app, buf, cx, y, sq),
    }
    if app.show_footer() {
        let fy = y + body_h;
        let hints = footer_hints(app.region, app.section, app.download_focus(), app.seed_focus(), app.results_focused() && app.mode == ResultMode::Detail);
        let gap = "   ";
        let mut parts: Vec<(String, Style)> = vec![];
        for (i, h) in hints.iter().enumerate() {
            if i > 0 {
                parts.push((gap.into(), dim()));
            }
            parts.push((h.keys.into(), fg(ALT)));
            parts.push((format!(" {}", crate::i18n::tr(h.label)), dim()));
        }
        let refs: Vec<(&str, Style)> = parts.iter().map(|(t, s)| (t.as_str(), *s)).collect();
        spans(buf, x0, fy, inner_w as usize, &refs);
    }
}

fn sidebar(app: &App, buf: &mut Buffer, x: u16, y: u16) {
    let focused = app.region == Region::Sidebar && !app.overlay_open();
    let mut row = y;
    for (gi, group) in [&Section::CATEGORIES[..], &Section::LIBRARY[..]].iter().enumerate() {
        if gi > 0 {
            row += 1;
        }
        for s in group.iter() {
            let selected = *s == app.section;
            if selected {
                let c = if focused { BRIGHT } else { RULE };
                let st = if focused { bold(fg(c)) } else { fg(c) };
                put(buf, x, row, 1, icon::BAR, st);
            }
            let st = if selected {
                let s = fg(if focused { ACCENT } else { ALT });
                if focused { bold(s) } else { s }
            } else {
                dim()
            };
            let n = put(buf, x + GUTTER, row, (RAIL_WIDTH - GUTTER) as usize, s.label(), st);
            let count = match s {
                Section::Downloads => app.active_count(),
                Section::Seeding => app.seeding_count(),
                _ => 0,
            };
            if count > 0 {
                put(buf, x + GUTTER + n, row, (RAIL_WIDTH - GUTTER - n) as usize, &format!(" ({count})"), dim());
            }
            row += 1;
        }
    }
}

// ---- results -----------------------------------------------------------------

const MARK_W: u16 = 2;

fn results(app: &App, buf: &mut Buffer, x: u16, y: u16, sq: bool) {
    let w = app.content_width();
    let focused = app.results_focused();
    let editing = focused && app.mode == ResultMode::Search;
    search_bar(buf, x, y, w, &app.query, editing.then_some(&app.search_field), crate::i18n::tr(PLACEHOLDER), sq);
    let py = y + 4;
    let outer = app.results_panel_outer();
    let detail = focused && app.mode == ResultMode::Detail && app.detail.is_some();
    let title = if detail { "details" } else if app.browsing() { "latest" } else { "results" };
    let count = (!app.list.is_empty() && !detail).then(|| format!("({})", app.list.len()));
    let inner = panel(buf, x, py, w, outer, title, count.as_deref(), focused && app.mode != ResultMode::Search, sq);
    if detail {
        draw_detail(buf, inner, app.detail.as_ref().unwrap());
    } else {
        draw_result_rows(app, buf, inner, focused);
    }
    if app.filter_visible() {
        let fy = py + outer + 1;
        let fx = x + 1;
        let label = crate::i18n::trf("Filter {} ", &[&(icon::POINTER)]);
        let n = put(buf, fx, fy, w as usize, &label, fg(ACCENT));
        let fw = (w as i32 - 10).max(1) as u16;
        if focused && app.mode == ResultMode::Filter {
            draw_field(buf, fx + n, fy, fw, &app.filter_field, "");
        } else {
            put(buf, fx + n, fy, fw as usize, &app.text_filter, Style::default());
        }
    }
}

fn draw_status(app: &App, buf: &mut Buffer, x: u16, y: u16, w: usize) {
    match app.results_status() {
        Status::Spinner(label) => {
            spans(buf, x, y, w, &[(spinner_frame(app), fg(ACCENT)), (&format!(" {label}"), dim())]);
        }
        Status::HeadSpinner(head) => {
            spans(buf, x, y, w, &[(&format!("{head}  "), dim()), (spinner_frame(app), fg(ACCENT))]);
        }
        Status::Dim(t) => {
            put(buf, x, y, w, &t, dim());
        }
        Status::Warn(t) => {
            put(buf, x, y, w, &t, fg(WARN));
        }
        Status::DimWarn(a, b) => {
            spans(buf, x, y, w, &[(&a, dim()), (&b, fg(WARN))]);
        }
    }
}

fn draw_result_rows(app: &App, buf: &mut Buffer, inner: Rect, focused: bool) {
    let (x, w) = (inner.x, inner.width as usize);
    draw_status(app, buf, x, inner.y, w);
    if app.no_sources() {
        for (i, line) in NO_SOURCES_HINT.iter().enumerate() {
            let y = inner.y + 2 + i as u16;
            if y >= inner.y + inner.height {
                break;
            }
            put(buf, x, y, w, crate::i18n::tr(line), dim());
        }
        return;
    }
    if app.list.is_empty() {
        return;
    }
    let show_stats = app.list.iter().any(|r| r.size_bytes > 0 || r.seeders > 0);
    let num_w = app.list.len().to_string().len().max(2) as u16;
    // columns from the right
    let src_w = 4u16;
    let right_w: u16 = if show_stats { 1 + 10 + 1 + 9 } else { 1 + 12 } + 1 + src_w;
    let name_x = x + GUTTER + MARK_W + num_w + 1;
    let name_w = (x + inner.width).saturating_sub(name_x + right_w) as usize;
    let col_x = name_x + name_w as u16;
    let hy = inner.y + 2;
    let hs = bold(dim());
    put_right(buf, x + GUTTER + MARK_W, hy, num_w as usize, "#", hs);
    put(buf, name_x, hy, name_w, crate::i18n::tr("Name"), hs);
    let sort_mark = |field: SortField, label: &str| -> (String, bool) {
        match app.sort {
            Sort::By(f, asc) if f == field => (format!("{}{label}", sort_arrow(asc)), true),
            _ => (label.to_string(), false),
        }
    };
    let head_cell = |buf: &mut Buffer, cx: u16, cw: usize, field: Option<SortField>, label: &str| {
        let (t, marked) = field.map(|f| sort_mark(f, label)).unwrap_or((label.to_string(), false));
        put_right(buf, cx, hy, cw, &t, hs);
        if marked {
            let ax = cx + (cw - sw(&t)) as u16;
            put(buf, ax, hy, 1, &t.chars().next().unwrap().to_string(), bold(fg(ACCENT)));
        }
    };
    let mut cx = col_x + 1;
    if show_stats {
        head_cell(buf, cx, 10, Some(SortField::Size), crate::i18n::tr("Size"));
        cx += 11;
        head_cell(buf, cx, 9, Some(SortField::Seeders), "Seed:Lch");
        cx += 10;
    } else {
        head_cell(buf, cx, 12, None, crate::i18n::tr("Added"));
        cx += 13;
    }
    head_cell(buf, cx, 4, Some(SortField::Source), crate::i18n::tr("Src"));

    let (start, rows) = results_window(app);
    let clamped = app.clamped();
    for (i, r) in app.list.iter().skip(start).take(rows).enumerate() {
        let ry = hy + 1 + i as u16;
        if ry >= inner.y + inner.height {
            break;
        }
        let index = start + i;
        let here = index == clamped && focused && app.mode == ResultMode::List;
        if here {
            put(buf, x, ry, 2, icon::POINTER, fg(ACCENT));
        }
        if app.marked.contains(&r.info_hash) {
            put(buf, x + GUTTER, ry, 2, icon::DONE, fg(GOOD));
        }
        put_right(buf, x + GUTTER + MARK_W, ry, num_w as usize, &(index + 1).to_string(), dim());
        put(buf, name_x, ry, name_w, &clean_text(&r.name), row_style(here, here.then_some(ACCENT)));
        let mut cx = col_x + 1;
        if show_stats {
            let size = if r.size_bytes > 0 { format_bytes(r.size_bytes) } else { "-".into() };
            put_right(buf, cx, ry, 10, &size, row_style(here, None));
            cx += 11;
            let health = if r.seeders > 0 || r.leechers > 0 {
                format!("{}:{}", format_count(r.seeders as u64), format_count(r.leechers as u64))
            } else {
                "-".into()
            };
            put_right(buf, cx, ry, 9, &health, row_style(here, (r.seeders > 0).then_some(GOOD)));
            cx += 10;
        } else {
            let added = format_relative(r.added);
            put_right(buf, cx, ry, 12, if added.is_empty() { "-" } else { &added }, row_style(here, None));
            cx += 13;
        }
        let (tag, c) = source_style(Some(&r.source));
        put_right(buf, cx, ry, 4, &tag, row_style(here, Some(c)));
    }
}

fn draw_detail(buf: &mut Buffer, inner: Rect, r: &TorrentResult) {
    let (x, w) = (inner.x, inner.width as usize);
    let mut y = inner.y;
    let (tag, tc) = source_style(Some(&r.source));
    let tag_w = sw(&tag);
    put(buf, x, y, w.saturating_sub(tag_w + 2), &clean_text(&r.name), bold(fg(TEXT)));
    put_right(buf, x + w as u16 - tag_w as u16, y, tag_w, &tag, bold(fg(tc)));
    y += 1;
    rule(buf, x, y, w as u16);
    y += 2;
    let row = |buf: &mut Buffer, y: u16, label: &str, parts: &[(&str, Style)]| {
        put(buf, x, y, 9, label, dim());
        spans(buf, x + 9, y, w.saturating_sub(9), parts);
    };
    let size = format_bytes(r.size_bytes);
    if r.size_bytes > 0 {
        row(buf, y, crate::i18n::tr("Size"), &[(&size, fg(TEXT))]);
    } else {
        row(buf, y, crate::i18n::tr("Size"), &[("unknown", dim())]);
    }
    y += 1;
    if r.seeders > 0 || r.leechers > 0 {
        let s = r.seeders.to_string();
        let rest = format!(" seeders {} {} leechers", icon::DOT, r.leechers);
        let ss = if r.seeders > 0 { bold(fg(GOOD)) } else { Style::default() };
        row(buf, y, crate::i18n::tr("Health"), &[(&s, ss), (&rest, dim())]);
    } else {
        row(buf, y, crate::i18n::tr("Health"), &[("unknown", dim())]);
    }
    y += 1;
    if let Some(n) = r.num_files.filter(|n| *n > 0) {
        row(buf, y, crate::i18n::tr("Files"), &[(&n.to_string(), dim())]);
        y += 1;
    }
    let date = format_relative(r.added);
    if !date.is_empty() {
        row(buf, y, crate::i18n::tr("Added"), &[(&date, dim())]);
        y += 1;
    }
    let alt_dim = fg(ALT).add_modifier(Modifier::DIM);
    if r.info_hash.starts_with(LINK_KEY) {
        row(buf, y, "Hash", &[(crate::i18n::tr("known once added"), dim())]);
    } else {
        row(buf, y, "Hash", &[(&strip_control(&r.info_hash), alt_dim)]);
    }
    y += 1;
    if r.magnet.is_empty() {
        row(buf, y, "Magnet", &[(crate::i18n::tr("none, added through its torrent file"), dim())]);
    } else {
        row(buf, y, "Magnet", &[(&strip_control(&r.magnet), alt_dim)]);
    }
    y += 2;
    let sep = format!("  {}  ", icon::DOT);
    let k = bold(fg(ACCENT));
    spans(
        buf,
        x,
        y,
        w,
        &[
            ("d", k),
            (crate::i18n::tr(" Download"), fg(TEXT)),
            (&sep, dim()),
            ("y", k),
            (crate::i18n::tr(" Copy"), fg(TEXT)),
            (&sep, dim()),
            ("e", k),
            (crate::i18n::tr(" Export"), fg(TEXT)),
            (&sep, dim()),
            ("esc", fg(ALT)),
            (crate::i18n::tr(" back"), dim()),
        ],
    );
}

// ---- downloads ---------------------------------------------------------------

const ROWS_PER_ACTIVE: usize = 2;
const DEEP: Color = theme::hex(0xce412b);

fn status_color(s: DownloadStatus) -> Color {
    match s {
        DownloadStatus::Failed => BAD,
        DownloadStatus::Paused | DownloadStatus::Queued => PAUSED,
        _ => ACCENT,
    }
}
fn status_icon(s: DownloadStatus) -> &'static str {
    match s {
        DownloadStatus::Failed => icon::ERROR,
        DownloadStatus::Paused => icon::PAUSE,
        DownloadStatus::Queued => icon::PENDING,
        DownloadStatus::Completed => icon::DONE,
        DownloadStatus::Downloading => icon::DOWN,
    }
}

pub fn pct(it: &QueueItem) -> u32 {
    (it.progress.clamp(0.0, 1.0) * 100.0).floor() as u32
}

pub fn right_stats(it: &QueueItem) -> String {
    let p = pct(it);
    match it.status {
        DownloadStatus::Downloading => {
            if let Some(te) = it.tracker_error.as_ref().filter(|_| it.peers == 0) {
                return format!("{p}%  {te}");
            }
            let speed = format_bytes_per_sec(it.speed);
            let speed = if speed.is_empty() { "…".to_string() } else { speed };
            let eta = it.eta.filter(|e| *e > 0).map(|e| format!("  {}", format_eta_short(Some(e)))).unwrap_or_default();
            format!("{p}%  {speed}  {}{}{eta}", icon::PEER, it.peers)
        }
        DownloadStatus::Paused => crate::i18n::trf("paused  {p}%", &[&p]),
        DownloadStatus::Queued => crate::i18n::trf("queued  {p}%", &[&p]),
        DownloadStatus::Completed => "done".into(),
        DownloadStatus::Failed => truncate(it.error.as_deref().unwrap_or("failed"), 28),
    }
}

fn ramp(t: f64, deep: Color, mid: Color, bright: Color) -> Color {
    if t <= 0.5 { lerp(deep, mid, t / 0.5) } else { lerp(mid, bright, (t - 0.5) / 0.5) }
}

fn progress_bar(buf: &mut Buffer, x: u16, y: u16, width: usize, pct: u32, color: Color, animate: bool, tick: u64) {
    let filled = ((pct.min(100) as f64 / 100.0) * width as f64).round() as usize;
    let denom = (width.max(2) - 1) as f64;
    let (deep, mid, bright) = if animate {
        (DEEP, ACCENT, BRIGHT)
    } else {
        (lerp(color, Color::Rgb(0, 0, 0), 0.3), color, lerp(color, TEXT, 0.35))
    };
    let center = sheen_center(tick, sheen_period(width));
    for i in 0..width {
        if i < filled {
            let mut c = ramp(i as f64 / denom, deep, mid, bright);
            if animate {
                let k = sheen_intensity(i, center);
                if k > 0.0 {
                    c = lerp(c, SHEEN_PEAK, k);
                }
            }
            put(buf, x + i as u16, y, 1, "█", fg(c));
        } else {
            put(buf, x + i as u16, y, 1, "░", fg(RULE));
        }
    }
}

fn src_cell(buf: &mut Buffer, x: u16, y: u16, src: Option<&str>, here: bool) {
    let (tag, c) = source_style(src);
    match src {
        Some(_) => put_right(buf, x, y, 4, &tag, row_style(here, Some(c))),
        None => put_right(buf, x, y, 4, "mag", Style::default().add_modifier(Modifier::DIM).add_modifier(if here { Modifier::BOLD } else { Modifier::empty() })),
    }
}

fn downloads(app: &App, buf: &mut Buffer, x: u16, y: u16, sq: bool) {
    let w = app.content_width();
    let focused = app.content_focused();
    let panel_h = app.downloads_panel_h();
    let active = app.active();
    let recent = &app.history;
    let total = active.len() + recent.len();
    if total == 0 {
        let inner = panel(buf, x, y, w, panel_h, "downloads", None, focused, sq);
        put(buf, inner.x, inner.y, inner.width as usize, crate::i18n::tr("No downloads yet. Find something and press d to grab it."), dim());
        return;
    }
    let count = (!active.is_empty()).then(|| format!("({})", active.len()));
    let inner = panel(buf, x, y, w, panel_h, "downloads", count.as_deref(), focused, sq);
    let clamped = app.dl_cursor.min(total - 1);
    let in_active = clamped < active.len();
    let recent_cursor = clamped.saturating_sub(active.len());
    let has_active = !active.is_empty();
    let has_recent = !recent.is_empty();
    let header_rows = usize::from(has_recent);
    let ceiling = (panel_h as usize).saturating_sub(1).max(1);
    let mut gap_rows = usize::from(has_active && has_recent);
    let (mut max_active, mut max_recent) = (0usize, 0usize);
    if !has_recent {
        max_active = (ceiling / ROWS_PER_ACTIVE).max(1);
    } else if !has_active {
        max_recent = ceiling.saturating_sub(header_rows).max(1);
    } else {
        let mut budget = ceiling as i64 - header_rows as i64 - gap_rows as i64;
        if budget < ROWS_PER_ACTIVE as i64 + 1 {
            gap_rows = 0;
            budget = ceiling as i64 - header_rows as i64;
        }
        let budget = budget.max(0) as usize;
        let cap = ROWS_PER_ACTIVE.max((budget as f64 * 0.55).floor() as usize);
        max_active = active.len().min((cap / ROWS_PER_ACTIVE).max(1));
        max_recent = budget.saturating_sub(max_active * ROWS_PER_ACTIVE).max(1);
    }
    let a_start = window_start(if in_active { clamped } else { 0 }, active.len(), max_active);
    let r_start = window_start(if in_active { 0 } else { recent_cursor }, recent.len(), max_recent);
    let iw = inner.width as usize;
    let bar_w = ((iw as f64 * 0.4).floor() as usize).clamp(8, 28);
    let stats_w = iw.saturating_sub(4 + bar_w + 2).max(6);
    let name_x = inner.x + 4;
    let right = 1 + 10 + 1 + 4;
    let name_w = iw.saturating_sub(4 + right);
    let bottom = inner.y + inner.height;
    let mut ry = inner.y;
    for (i, it) in active.iter().skip(a_start).take(max_active).enumerate() {
        if ry + 1 >= bottom + 1 {
            break;
        }
        let here = a_start + i == clamped && focused && in_active;
        let sc = status_color(it.status);
        if here {
            put(buf, inner.x, ry, 2, icon::POINTER, bold(fg(ACCENT)));
        }
        put(buf, inner.x + 2, ry, 2, status_icon(it.status), fg(sc));
        put(buf, name_x, ry, name_w, &clean_text(&it.name), row_style(here, here.then_some(ACCENT)));
        let size = if it.total_bytes > 0 { format_bytes(it.total_bytes) } else { "-".into() };
        put_right(buf, name_x + name_w as u16 + 1, ry, 10, &size, row_style(here, None));
        src_cell(buf, name_x + name_w as u16 + 12, ry, it.source.as_deref(), here);
        ry += 1;
        if ry < bottom {
            let animate = it.status == DownloadStatus::Downloading;
            progress_bar(buf, inner.x + 4, ry, bar_w, pct(it), sc, animate, app.tick);
            put(buf, inner.x + 4 + bar_w as u16 + 2, ry, stats_w, &truncate(&right_stats(it), stats_w), dim());
        }
        ry += 1;
    }
    if has_recent {
        ry += gap_rows as u16;
        let head = if recent.len() > 1 { crate::i18n::trf("Recently downloaded  ({})", &[&(recent.len())]) } else { crate::i18n::tr("Recently downloaded").into() };
        put(buf, inner.x, ry, iw, &head, dim());
        ry += 1;
        let right = 1 + 10 + 1 + 12 + 1 + 4;
        let name_w = iw.saturating_sub(4 + right);
        for (i, h) in recent.iter().skip(r_start).take(max_recent).enumerate() {
            if ry >= bottom {
                break;
            }
            let here = r_start + i == recent_cursor && focused && !in_active;
            if here {
                put(buf, inner.x, ry, 2, icon::POINTER, bold(fg(ACCENT)));
            }
            let check = if here { fg(GOOD) } else { fg(GOOD).add_modifier(Modifier::DIM) };
            put(buf, inner.x + 2, ry, 2, icon::DONE, check);
            put(buf, name_x, ry, name_w, &clean_text(&h.name), row_style(here, here.then_some(ACCENT)));
            let mut cx = name_x + name_w as u16 + 1;
            let size = if h.size_bytes > 0 { format_bytes(h.size_bytes) } else { "-".into() };
            put_right(buf, cx, ry, 10, &size, row_style(here, None));
            cx += 11;
            let when = format_relative(Some(h.completed_at / 1000));
            put_right(buf, cx, ry, 12, if when.is_empty() { "-" } else { &when }, row_style(here, None));
            cx += 13;
            src_cell(buf, cx, ry, h.source.as_deref(), here);
            ry += 1;
        }
    }
}

// ---- seeding -----------------------------------------------------------------

fn seeding(app: &App, buf: &mut Buffer, x: u16, y: u16, sq: bool) {
    let w = app.content_width();
    let focused = app.content_focused();
    let panel_h = app.downloads_panel_h();
    let total = app.history.len();
    if total == 0 {
        let inner = panel(buf, x, y, w, panel_h, "seeding", None, focused, sq);
        put(
            buf,
            inner.x,
            inner.y,
            inner.width as usize,
            crate::i18n::tr("Nothing here yet. Downloads start seeding automatically when they finish, and show up here."),
            dim(),
        );
        return;
    }
    let sc = app.seeding_count();
    let count = (sc > 0).then(|| format!("({sc})"));
    let inner = panel(buf, x, y, w, panel_h, "seeding", count.as_deref(), focused, sq);
    let iw = inner.width as usize;
    let (mut up, mut peers, mut shared) = (0u64, 0u32, 0u64);
    for s in &app.seeds {
        shared += s.uploaded;
        if s.status == SeedStatus::Seeding {
            up += s.upload_speed;
            peers += s.peers;
        }
    }
    if sc > 0 {
        let speed = format_bytes_per_sec(up);
        let speed = if speed.is_empty() { "0 B/s".to_string() } else { speed };
        let a = format!("{} {speed}", icon::UP);
        let b = crate::i18n::trf("  {}  {peers} peers  {}  {} shared back", &[&(icon::DOT), &peers, &(icon::DOT), &(format_bytes(shared))]);
        spans(buf, inner.x, inner.y, iw, &[(&a, fg(GOOD)), (&b, fg(GOOD).add_modifier(Modifier::DIM))]);
    } else {
        put(buf, inner.x, inner.y, iw, crate::i18n::tr("Downloads seed automatically when they finish. Press p to pause or resume any of them."), dim());
    }
    let (size_w, status_w, src_w) = (10usize, 14usize, 4usize);
    let name_x = inner.x + 4 + 1;
    let name_w = iw.saturating_sub(5 + 1 + size_w + 1 + status_w + 1 + src_w);
    let hy = inner.y + 2;
    let hs = bold(dim());
    put(buf, name_x, hy, name_w, crate::i18n::tr("Name"), hs);
    let mut cx = name_x + name_w as u16 + 1;
    put_right(buf, cx, hy, size_w, crate::i18n::tr("Size"), hs);
    cx += size_w as u16 + 1;
    put_right(buf, cx, hy, status_w, "Status", hs);
    cx += status_w as u16 + 1;
    put_right(buf, cx, hy, src_w, crate::i18n::tr("Src"), hs);

    let rows = (inner.height as usize).saturating_sub(3).max(1);
    let clamped = app.seed_cursor.min(total - 1);
    let start = window_start(clamped, total, rows);
    for (i, h) in app.history.iter().skip(start).take(rows).enumerate() {
        let ry = hy + 1 + i as u16;
        if ry >= inner.y + inner.height {
            break;
        }
        let here = start + i == clamped && focused;
        let seed = app.seed_for(&h.id);
        let (g, gc) = match seed.map(|s| s.status) {
            None => (icon::DONE, GOOD),
            Some(SeedStatus::Seeding) => (icon::UP, GOOD),
            Some(SeedStatus::Paused) => (icon::PAUSE, PAUSED),
            Some(SeedStatus::Missing) => (icon::WARN, WARN),
        };
        if here {
            put(buf, inner.x, ry, 2, icon::POINTER, bold(fg(ACCENT)));
        }
        let gs = if seed.is_none() && !here { fg(gc).add_modifier(Modifier::DIM) } else { fg(gc) };
        put(buf, inner.x + 2, ry, 2, g, gs);
        put(buf, name_x, ry, name_w, &clean_text(&h.name), row_style(here, here.then_some(ACCENT)));
        let mut cx = name_x + name_w as u16 + 1;
        let size = if h.size_bytes > 0 { format_bytes(h.size_bytes) } else { "-".into() };
        put_right(buf, cx, ry, size_w, &size, row_style(here, None));
        cx += size_w as u16 + 1;
        let (text, color) = match seed {
            None => ("ready".to_string(), None),
            Some(s) if s.status == SeedStatus::Seeding => {
                if let Some(te) = s.tracker_error.as_ref().filter(|_| s.peers == 0) {
                    (te.trim_start_matches("tracker ").to_string(), Some(WARN))
                } else {
                    let sp = format_bytes_per_sec(s.upload_speed);
                    let sp = if sp.is_empty() { "0 B/s".to_string() } else { sp };
                    (format!("{}{sp} {}{}", icon::UP, icon::PEER, s.peers), Some(GOOD))
                }
            }
            Some(s) if s.status == SeedStatus::Paused => ("paused".into(), None),
            Some(_) => (crate::i18n::tr("file gone").into(), Some(WARN)),
        };
        put_right(buf, cx, ry, status_w, &truncate(&text, status_w), row_style(here, color));
        cx += status_w as u16 + 1;
        src_cell(buf, cx, ry, h.source.as_deref(), here);
    }
}

// ---- overlays ----------------------------------------------------------------

fn boxed(buf: &mut Buffer, x: u16, y: u16, w: u16, h: u16, color: Color, square: bool) {
    let [tl, tr, bl, br] = corners(square);
    let st = fg(color);
    let line = "─".repeat(w.saturating_sub(2) as usize);
    put(buf, x, y, w as usize, &format!("{tl}{line}{tr}"), st);
    for r in 1..h.saturating_sub(1) {
        put(buf, x, y + r, 1, "│", st);
        put(buf, x + w - 1, y + r, 1, "│", st);
    }
    put(buf, x, y + h - 1, w as usize, &format!("{bl}{line}{br}"), st);
}

fn help_overlay(app: &App, buf: &mut Buffer, x: u16, y: u16, area: Rect) {
    let cols = area.width as usize;
    let rows = area.height as usize;
    let m = pick_layout(cols);
    let width = m.width.min(cols.saturating_sub(2));
    let foot_full = crate::i18n::tr("Your downloaded files always stay on disk.");
    let short = rows < m.grid_h + 12 || width.saturating_sub(FRAME) < foot_full.len();
    let pad_y = if short { 0 } else { 1 };
    let height = 2 + 2 * pad_y + 2 + m.grid_h + if short { 1 } else { 3 };
    let border = lerp(ACCENT, RULE, 0.55);
    boxed(buf, x, y, width as u16, height as u16, border, square(app));
    let ix = x + 2;
    let iw = width.saturating_sub(FRAME);
    let mut cy = y + 1 + pad_y as u16;
    put(buf, ix, cy, iw, crate::i18n::tr("Keyboard"), bold(fg(ACCENT)));
    cy += 2;
    let mut col_x = ix;
    for (ci, col) in m.layout.iter().enumerate() {
        let cw = m.col_widths[ci].min(iw);
        let mut gy = cy;
        for (pos, gi) in col.iter().enumerate() {
            if pos > 0 {
                gy += 1;
            }
            let g = &HELP_GROUPS[*gi];
            put(buf, col_x, gy, cw, crate::i18n::tr(g.title), bold(Style::default()));
            gy += 1;
            let kw = key_w(*gi);
            for h in g.hints {
                put(buf, col_x, gy, kw.min(cw), h.keys, fg(ALT));
                put(buf, col_x + kw as u16, gy, cw.saturating_sub(kw), crate::i18n::tr(h.label), dim());
                gy += 1;
            }
        }
        col_x += (cw + COL_GAP) as u16;
    }
    cy += m.grid_h as u16;
    if short {
        put(buf, ix, cy, iw, &crate::i18n::trf("? or esc closes {} files stay on disk", &[&(icon::DOT)]), dim());
    } else {
        put(buf, ix, cy + 1, iw, foot_full, dim());
        put(buf, ix, cy + 2, iw, crate::i18n::tr("Press ? or esc to close"), dim());
    }
}

fn prompt_hints(buf: &mut Buffer, x: u16, y: u16, submit: &str) {
    let sep = format!("  {}  ", icon::DOT);
    let s = format!(" {submit}");
    spans(buf, x, y, 80, &[("↵", bold(fg(ACCENT))), (&s, fg(TEXT)), (&sep, dim()), ("esc", fg(ALT)), (crate::i18n::tr(" cancel"), dim())]);
}

fn prompt(app: &App, p: &Prompt, buf: &mut Buffer, x: u16, y: u16, cols: u16, sq: bool) {
    let (title, field, subject, submit, width, placeholder) = match p {
        Prompt::Folder(f) => (crate::i18n::tr("default download folder"), f, None, "save", 62, "~/Downloads/torust"),
        Prompt::Trackers(f) => (
            crate::i18n::tr("extra trackers"),
            f,
            Some(trackers_status(&app.config.trackers, &f.value())),
            "save",
            78,
            "udp://tracker.example:1337/announce, https://...",
        ),
        Prompt::DownloadTo { inputs, field, .. } => {
            (crate::i18n::tr("download to"), field, Some(download_subject(inputs)), "download", 62, "~/Downloads/torust")
        }
    };
    let w = (cols as i32 - 4).min(width).max(24) as u16;
    let h = if subject.is_some() { 3 } else { 2 };
    let inner = panel(buf, x, y, w, h, title, None, true, sq);
    let mut ry = inner.y;
    if let Some(s) = &subject {
        put(buf, inner.x, ry, inner.width as usize, s, dim());
        ry += 1;
    }
    put(buf, inner.x, ry, 2, &format!("{} ", icon::POINTER), fg(ACCENT));
    draw_field(buf, inner.x + 2, ry, (w as i32 - 6).max(1) as u16, field, placeholder);
    prompt_hints(buf, x, y + h + 2, submit);
}
