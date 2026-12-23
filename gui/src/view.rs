//! Rendering only: `view(&State)` builds the widget tree. No state changes here.
use crate::graph::{self, SpeedGraph};
use crate::motion;
use crate::icons::{icon, icon_w, logo, Icon};
use crate::prefs::FinishAction;
use crate::state::*;
use crate::theme::{self, Fill as BarFill, *};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::text::{Span, Wrapping};
use iced::widget::{
    button, canvas, center, column, container, hover, mouse_area, opaque, progress_bar, responsive, rich_text, row, scrollable, space,
    span, stack, text, text_input, Column, Row,
};
use iced::{Alignment, Color, Element, Font, Length, Padding};
use torust::types::*;
use torust::util::format::{format_bytes_per_sec, format_eta_short, format_relative};

mod files;
mod fx;
mod http;
mod integration;
mod picker;
use http::{http_card, http_inspector, incoming_sheet};
use integration::integration_view;

type El<'a> = Element<'a, Message>;

const FILL: Length = Length::Fill;

// ---- small helpers ------------------------------------------------------------------

fn t<'a>(s: impl text::IntoFragment<'a>, size: f32, color: Color) -> text::Text<'a> {
    text(s).size(size).color(color).font(INTER)
}
fn tm<'a>(s: impl text::IntoFragment<'a>, size: f32, color: Color) -> text::Text<'a> {
    text(s).size(size).color(color).font(INTER_MEDIUM)
}
fn ts<'a>(s: impl text::IntoFragment<'a>, size: f32, color: Color) -> text::Text<'a> {
    text(s).size(size).color(color).font(INTER_SEMIBOLD)
}
fn one_line<'a>(s: impl text::IntoFragment<'a>, size: f32, color: Color, font: Font) -> text::Text<'a> {
    text(s).size(size).color(color).font(font).wrapping(Wrapping::None)
}
fn sp<'a>(s: impl Into<String>, color: Color, font: Font) -> Span<'a, (), Font> {
    span(s.into()).color(color).font(font)
}
fn hfill() -> space::Space {
    space::horizontal()
}
fn gap(w: f32) -> space::Space {
    space().width(w).height(w)
}

/// Clip to `max` chars with an ellipsis (iced has no text-overflow).
fn clip(s: &str, max: usize) -> String {
    torust::util::format::truncate(s, max)
}

/// "5.91 GB", "218 GB", "410 MB" (three significant digits at most).
pub fn size(n: u64) -> String {
    if n == 0 {
        return "—".into();
    }
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    match (i, v) {
        (0, _) => format!("{n} B"),
        (_, v) if v >= 100.0 => format!("{v:.0} {}", U[i]),
        (_, v) if v >= 10.0 => format!("{v:.1} {}", U[i]),
        _ => format!("{v:.2} {}", U[i]),
    }
}

/// 1204 -> "1,204".
pub fn thousands(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, c) in s.chars().enumerate() {
        if i > 0 && (s.len() - i) % 3 == 0 {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// One line of text that ends in "…" when it is wider than the space it gets.
/// iced has no text-overflow, so this estimates Inter's average advance
/// (~0.56 em, leaning wide for Medium) from the width `responsive` hands us and clips to that.
fn ell<'a>(s: String, size: f32, color: Color, font: Font) -> El<'a> {
    container(responsive(move |avail| {
        let max = ((avail.width / (size * 0.56)).floor() as usize).max(4);
        El::from(one_line(clip(&s, max), size, color, font))
    }))
    .width(FILL)
    .height((size * 1.35).ceil())
    .clip(true)
    .into()
}

/// Clip an element to the space it is given (no overflow into neighbours).
fn fit<'a>(e: impl Into<El<'a>>) -> El<'a> {
    container(e).width(FILL).clip(true).into()
}

fn vscroll<'a>(content: impl Into<El<'a>>) -> scrollable::Scrollable<'a, Message> {
    scrollable(content)
        .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(6).scroller_width(6).spacing(8)))
        .style(theme::scroll)
}

/// "2.48 of 5.91 GB" (both numbers in the larger unit).
pub fn of_size(done: u64, total: u64) -> String {
    const U: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut i = 0;
    let mut tot = total as f64;
    while tot >= 1024.0 && i < U.len() - 1 {
        tot /= 1024.0;
        i += 1;
    }
    let d = done as f64 / 1024f64.powi(i as i32);
    if i == 0 {
        format!("{done} of {total} B")
    } else {
        format!("{d:.2} of {tot:.2} {}", U[i])
    }
}

/// ("18.0", "MB/s"); ("0", "B/s") for idle.
pub fn rate_parts(n: u64) -> (String, String) {
    let s = format_bytes_per_sec(n);
    match s.split_once(' ') {
        Some((a, b)) => (a.to_string(), b.to_string()),
        None => ("0".into(), "B/s".into()),
    }
}

pub fn rate(n: u64) -> String {
    if n == 0 {
        "0 B/s".into()
    } else {
        format_bytes_per_sec(n)
    }
}

/// "2d" / "4mo" / "1y" from unix seconds.
pub fn age(added: Option<i64>) -> String {
    let r = format_relative(added);
    if r.is_empty() {
        return "—".into();
    }
    r.trim_end_matches(torust::i18n::tr(" ago")).split(' ').next().unwrap_or("").replace("hr", "h")
}

fn ago_ms(ms: i64) -> String {
    let r = format_relative(Some(ms / 1000));
    if r == "now" {
        torust::i18n::tr("just now").into()
    } else {
        r.replace("hr", " hr").replace(torust::i18n::tr("m ago"), torust::i18n::tr(" min ago")).replace("  ", " ")
    }
}

/// "~/Downloads/torust" for a folder under home.
pub(crate) fn short_dir(p: &str) -> String {
    let home = torust::config::home();
    let h = home.to_string_lossy();
    match p.strip_prefix(h.as_ref()) {
        Some(rest) if !h.is_empty() => format!("~{rest}"),
        _ => p.to_string(),
    }
}

/// A state word with its mark: a dot, a hollow ring (queued) or a small icon.
#[derive(Clone, Copy)]
enum Mark {
    Dot,
    Ring,
    Icon(Icon),
}

fn state_word<'a>(label: impl Into<String>, color: Color, mark: Mark) -> El<'a> {
    let m: El<'a> = match mark {
        Mark::Dot => container(space()).width(6).height(6).style(theme::dot(color)).into(),
        Mark::Ring => container(space()).width(7).height(7).style(theme::ring(color)).into(),
        Mark::Icon(i) => icon_w(i, 13.0, color, 2.2).into(),
    };
    row![m, one_line(label.into(), 13.5, color, INTER_MEDIUM)].spacing(7).align_y(Alignment::Center).into()
}

fn icon_button<'a>(i: Icon, msg: Message, accent: bool) -> El<'a> {
    icon_button_sized(i, msg, accent, 32.0)
}

fn icon_button_sized<'a>(i: Icon, msg: Message, accent: bool, side: f32) -> El<'a> {
    let b = button(center(icon(i, 16.0, TEXT2).style(move |_, s| iced::widget::svg::Style {
        color: Some(match (matches!(s, iced::widget::svg::Status::Hovered), accent) {
            (true, true) => ACCENT_TEXT,
            (true, false) => TEXT,
            _ => TEXT2,
        }),
    })))
    .width(side)
    .height(side)
    .padding(0)
    .style(icon_btn(accent))
    .on_press(msg);
    fx::sink(b)
}

/// A button that sinks while held (disabled ones stay put).
fn pressable<'a>(b: button::Button<'a, Message>, live: bool) -> El<'a> {
    if live {
        fx::sink(b)
    } else {
        b.into()
    }
}

/// A text button with an optional icon (40 px tall). Disabled ones grey out.
fn pill<'a>(
    ic: Option<Icon>,
    label: &'a str,
    msg: Option<Message>,
    style: fn(&iced::Theme, button::Status) -> button::Style,
    fg: Color,
) -> El<'a> {
    let live = msg.is_some();
    pressable(pill_button(ic, label, msg, style, fg), live)
}

fn pill_button<'a>(
    ic: Option<Icon>,
    label: &'a str,
    msg: Option<Message>,
    style: fn(&iced::Theme, button::Status) -> button::Style,
    fg: Color,
) -> button::Button<'a, Message> {
    let fg = if msg.is_none() { TEXT3 } else { fg };
    let mut r = Row::new().spacing(8).align_y(Alignment::Center);
    if let Some(i) = ic {
        r = r.push(icon_w(i, 16.0, fg, 2.0));
    }
    r = r.push(one_line(label, 14.0, fg, INTER_SEMIBOLD));
    button(r).padding([11, 16]).style(style).on_press_maybe(msg)
}

/// The small button (34 px) used inside rows and panels.
fn pill_sm<'a>(
    ic: Option<Icon>,
    label: &'a str,
    msg: Option<Message>,
    style: fn(&iced::Theme, button::Status) -> button::Style,
    fg: Color,
) -> El<'a> {
    let fg = if msg.is_none() { TEXT3 } else { fg };
    let live = msg.is_some();
    let mut r = Row::new().spacing(7).align_y(Alignment::Center);
    if let Some(i) = ic {
        r = r.push(icon_w(i, 14.0, if msg.is_some() && fg == TEXT { TEXT2 } else { fg }, 2.0));
    }
    r = r.push(one_line(label, 13.0, fg, INTER_SEMIBOLD));
    pressable(button(r).padding([8, 12]).style(style).on_press_maybe(msg), live)
}

fn hline<'a>() -> El<'a> {
    container(space()).width(FILL).height(1).style(theme::hairline).into()
}

/// Rows in one rounded list container with hairlines between them. A
/// selected row (`sel`) hides the lines on either side of it.
fn list_box<'a>(rows: Vec<(El<'a>, bool)>, inset: f32) -> El<'a> {
    let mut col = Column::new();
    let mut prev_sel = false;
    for (i, (r, sel)) in rows.into_iter().enumerate() {
        if i > 0 {
            let line: El<'a> = if prev_sel || sel { space().height(1).into() } else { hline() };
            col = col.push(container(line).padding(Padding { left: inset, right: 14.0, ..Padding::ZERO }));
        }
        col = col.push(r);
        prev_sel = sel;
    }
    container(col).padding(6).width(FILL).style(theme::card).into()
}

/// Peer health as three small bars: neutral greys, the lit ones in TEXT.
fn health_bars<'a>(peers: u32) -> El<'a> {
    let (c, n) = match peers {
        0 => (RED_TEXT, 0),
        1..=4 => (TEXT, 1),
        5..=19 => (TEXT, 2),
        _ => (TEXT, 3),
    };
    let mut r = Row::new().spacing(2).align_y(Alignment::End);
    for i in 0..3 {
        let on = i < n;
        r = r.push(container(space()).width(4).height((5 + i * 2) as f32).style(theme::dot(if on { c } else { TRACK })));
    }
    r.into()
}

fn header<'a>(title: &'a str, sub: El<'a>, action: Option<El<'a>>) -> El<'a> {
    // The text takes what the action leaves (it wraps, the action never shrinks).
    let mut r = Row::new().spacing(16).push(column![ts(title, 26.0, TEXT), sub].spacing(6).width(FILL)).align_y(Alignment::Start);
    if let Some(a) = action {
        r = r.push(a);
    }
    r.into()
}

fn fab<'a>() -> El<'a> {
    pill(Some(Icon::Plus), torust::i18n::tr("Add download"), Some(Message::OpenAdd), theme::fab, ON_ACCENT).into()
}

fn segmented_sized<'a, T: Copy + 'a>(items: Vec<(T, String, Option<usize>, bool)>, msg: impl Fn(T) -> Message + 'a, compact: bool) -> El<'a> {
    segmented_on(items, msg, compact, SURFACE)
}

/// A segmented control on a `ground` (BG inside a SURFACE panel).
fn segmented_on<'a, T: Copy + 'a>(items: Vec<(T, String, Option<usize>, bool)>, msg: impl Fn(T) -> Message + 'a, compact: bool, ground: Color) -> El<'a> {
    segments(items, msg, compact, ground, false)
}

/// `fill`: the segments share the control's whole width (each by the length
/// of its label, centred, with a slimmer side padding), so a control in a
/// narrow panel always fits inside its track.
fn segments<'a, T: Copy + 'a>(items: Vec<(T, String, Option<usize>, bool)>, msg: impl Fn(T) -> Message + 'a, compact: bool, ground: Color, fill: bool) -> El<'a> {
    let (pad, fs) = match (compact, fill) {
        (_, true) => ([6, 4], 12.5),
        (true, false) => ([6, 10], 12.5),
        (false, false) => ([7, 12], 13.5),
    };
    let mut r = Row::new().spacing(2);
    for (v, label, count, on) in items {
        // the share of the width: the label, its count, and room to breathe
        let chars = label.chars().count() + count.map(|c| c.to_string().len() + 1).unwrap_or(0) + 4;
        let mut inner = Row::new().spacing(6).align_y(Alignment::Center).push(one_line(label, fs, if on { TEXT } else { TEXT2 }, INTER_MEDIUM));
        if let Some(c) = count {
            inner = inner.push(one_line(c.to_string(), fs - 1.0, TEXT3, INTER_MEDIUM));
        }
        let b = if fill {
            button(container(inner).center_x(FILL)).width(Length::FillPortion(chars as u16))
        } else {
            button(inner)
        };
        r = r.push(fx::sink(b.padding(pad).style(theme::segment(on)).on_press(msg(v))));
    }
    let c = container(r).padding(4).style(theme::segments_box(ground));
    if fill { c.width(FILL).into() } else { c.into() }
}

fn empty_state<'a>(ic: Icon, title: &'a str, body: &'a str, action: Option<El<'a>>) -> El<'a> {
    let mut c = column![icon_w(ic, 28.0, TEXT3, 1.8), gap(2.0), ts(title, 18.0, TEXT), t(body, 13.5, TEXT2).align_x(Horizontal::Center),]
        .spacing(10)
        .align_x(Alignment::Center)
        .max_width(420);
    if let Some(a) = action {
        c = c.push(gap(8.0)).push(a);
    }
    center(c).padding(40).into()
}

// ---- root ----------------------------------------------------------------------------

/// Below this window width the sidebar folds to icons and side panels that
/// are only shortcuts step aside, so lists keep room for names.
pub const COMPACT_BELOW: f32 = 1100.0;

/// Width of the inspector panel (plus its 12 px margin to the window edge).
const INSPECTOR_W: f32 = 336.0;

pub fn view(s: &State) -> El<'_> {
    responsive(move |size| shell(s, size)).into()
}

fn shell(s: &State, size: iced::Size) -> El<'_> {
    let compact = size.width < COMPACT_BELOW;
    let main: El<'_> = match s.view {
        View::Search => search_view(s, compact),
        View::Downloads => downloads_view(s, compact),
        View::Seeding => seeding_view(s),
        View::History => history_view(s),
        View::Integration => integration_view(s),
        View::Settings => settings_view(s),
    };
    let body = row![sidebar(s, compact), container(main).width(FILL).height(FILL).style(theme::bg(BG))].height(FILL);
    let root = container(column![body, status_bar(s)]).style(theme::window).width(FILL).height(FILL);

    let mut layers: Vec<El<'_>> = vec![root.into()];
    if !s.toasts.is_empty() {
        layers.push(toasts(s));
    }
    if s.add_open {
        layers.push(modal(add_dialog(s), Message::CloseAdd));
    }
    // A torrent picker comes first; links waiting behind it show after.
    if let Some(p) = &s.picker {
        layers.push(modal(picker::picker_dialog(s, p, size.height), Message::PickerCancel));
    } else if let Some(i) = s.incoming.front() {
        layers.push(modal(incoming_sheet(s, i), Message::IncomingSkip));
    }
    if let Some(c) = &s.confirm {
        layers.push(modal(confirm_dialog(c), Message::ConfirmCancel));
    }
    if let Some(r) = &s.refresh {
        layers.push(modal(refresh_dialog(r), Message::RefreshCancel));
    }
    if let Some(e) = &s.limit_edit {
        layers.push(modal(limit_dialog(e), Message::LimitCancel));
    }
    // Last: it must be seen (and cancellable) over anything else.
    if let Some(f) = &s.finish {
        layers.push(modal(finish_dialog(f), Message::FinishCancel));
    }
    if s.file_hover {
        layers.push(drop_overlay());
    }
    if let Some(m) = s.menu.as_ref().and_then(|m| row_menu(s, m, size)) {
        layers.push(m);
    }
    fx::pointer(stack(layers).width(FILL).height(FILL))
}

/// Width of the right-click menu.
const MENU_W: f32 = 212.0;
const MENU_ITEM_H: f32 = 34.0;
const MENU_PAD: f32 = 6.0;

/// The right-click menu of a download row, under the pointer and inside the
/// window. Any press outside closes it; each item closes it as it runs.
fn row_menu<'a>(s: &'a State, m: &'a RowMenu, size: iced::Size) -> Option<El<'a>> {
    let mut items: Vec<(Icon, &'static str, Message, bool)> = Vec::new();
    if let Some(it) = s.items.iter().find(|i| i.id == m.id) {
        match it.status {
            DownloadStatus::Downloading | DownloadStatus::Queued => items.push((Icon::Pause, torust::i18n::tr("Pause"), Message::Pause(it.id.clone()), false)),
            DownloadStatus::Paused => items.push((Icon::Play, torust::i18n::tr("Resume"), Message::Resume(it.id.clone()), false)),
            DownloadStatus::Failed => items.push((Icon::Refresh, torust::i18n::tr("Retry"), Message::Retry(it.id.clone()), false)),
            DownloadStatus::Completed => {}
        }
        items.push((Icon::Bolt, torust::i18n::tr("Speed limit…"), Message::AskTorrentLimits(it.id.clone()), false));
        items.push((Icon::Folder, torust::i18n::tr("Open folder"), Message::OpenFolder(it.dir.clone()), false));
        items.push((Icon::Copy, torust::i18n::tr("Copy magnet link"), Message::CopyMagnet(it.magnet.clone()), false));
        items.push((Icon::Trash, torust::i18n::tr("Remove…"), Message::AskRemove(it.id.clone()), true));
    } else if let Some(h) = s.http.iter().find(|h| h.id == m.id) {
        use torust::http::HttpStatus;
        match h.status {
            HttpStatus::Running | HttpStatus::Queued => items.push((Icon::Pause, torust::i18n::tr("Pause"), Message::Pause(h.id.clone()), false)),
            HttpStatus::Paused => items.push((Icon::Play, torust::i18n::tr("Resume"), Message::Resume(h.id.clone()), false)),
            HttpStatus::Failed => items.push((Icon::Refresh, torust::i18n::tr("Retry"), Message::Retry(h.id.clone()), false)),
            HttpStatus::Completed => {}
        }
        items.push((Icon::Folder, torust::i18n::tr("Open folder"), Message::OpenFolder(h.dir.to_string_lossy().into_owned()), false));
        items.push((Icon::Copy, torust::i18n::tr("Copy link"), Message::CopyLink(h.url().to_string()), false));
        items.push((Icon::Trash, torust::i18n::tr("Remove…"), Message::AskRemove(h.id.clone()), true));
    } else {
        return None;
    }
    let h = items.len() as f32 * MENU_ITEM_H + 2.0 * MENU_PAD;
    let (x, y) = menu_origin(m.at, (MENU_W, h), (size.width, size.height));
    let mut col = Column::new();
    for (ic, label, msg, danger) in items {
        let c = if danger { RED_TEXT } else { TEXT };
        let line = row![icon_w(ic, 15.0, if danger { RED_TEXT } else { TEXT2 }, 2.0), one_line(label, 13.5, c, INTER_MEDIUM)].spacing(10).align_y(Alignment::Center);
        col = col.push(
            button(container(line).height(FILL).align_y(Vertical::Center))
                .padding([0, 10])
                .width(FILL)
                .height(MENU_ITEM_H)
                .style(theme::menu_item)
                .on_press(Message::MenuPick(Box::new(msg))),
        );
    }
    let card = container(col).padding(MENU_PAD).width(MENU_W).style(theme::menu);
    let backdrop = mouse_area(container(space()).width(FILL).height(FILL)).on_press(Message::MenuClose).on_right_press(Message::MenuClose);
    Some(stack![opaque(backdrop), container(opaque(card)).padding(Padding { left: x, top: y, ..Padding::ZERO })].width(FILL).height(FILL).into())
}

/// Where a menu of `menu` size opens for a press at `at`: below and right
/// of the pointer, moved back inside `window` (8 px margin) when it would
/// cross an edge.
pub fn menu_origin(at: (f32, f32), menu: (f32, f32), window: (f32, f32)) -> (f32, f32) {
    const M: f32 = 8.0;
    let x = if at.0 + menu.0 + M > window.0 { at.0 - menu.0 } else { at.0 };
    let y = if at.1 + menu.1 + M > window.1 { at.1 - menu.1 } else { at.1 };
    (x.min(window.0 - menu.0 - M).max(M), y.min(window.1 - menu.1 - M).max(M))
}

fn modal<'a>(dialog: El<'a>, cancel: Message) -> El<'a> {
    stack![
        opaque(mouse_area(container(space()).width(FILL).height(FILL).style(theme::scrim)).on_press(cancel)),
        center(opaque(dialog)),
    ]
    .into()
}

/// While a file is dragged over the window: a solid black scrim and one line.
fn drop_overlay<'a>() -> El<'a> {
    container(center(
        row![icon_w(Icon::Down, 20.0, TEXT2, 2.0), ts(torust::i18n::tr("Drop to add. You pick the files and the folder first."), 17.0, TEXT)]
            .spacing(12)
            .align_y(Alignment::Center),
    ))
    .width(FILL)
    .height(FILL)
    .style(theme::drop_overlay)
    .into()
}

fn toasts(s: &State) -> El<'_> {
    let mut c = Column::new().spacing(10).align_x(Alignment::End);
    for tst in &s.toasts {
        let ic = if tst.error { icon_w(Icon::Alert, 16.0, RED_TEXT, 2.0) } else { icon_w(Icon::Check, 16.0, GREEN, 2.2) };
        c = c.push(
            container(row![ic, t(clip(&tst.text, 80), 13.5, TEXT)].spacing(10).align_y(Alignment::Center))
                .padding([12, 18])
                .style(theme::toast(tst.error)),
        );
    }
    container(c)
        .width(FILL)
        .height(FILL)
        .align_x(Horizontal::Right)
        .align_y(Vertical::Bottom)
        .padding(Padding { top: 0.0, right: 24.0, bottom: 52.0, left: 0.0 })
        .into()
}

/// A dialog's title and the line under it.
fn dialog_head<'a>(title: impl text::IntoFragment<'a>, sub: El<'a>) -> El<'a> {
    column![ts(title, 20.0, TEXT), sub].spacing(4).width(FILL).into()
}

fn add_dialog(s: &State) -> El<'_> {
    let input = text_input(torust::i18n::tr("Paste a magnet, info hash, .torrent or https:// link"), &s.magnet_input)
        .on_input(Message::MagnetInput)
        .on_submit(Message::SubmitMagnet)
        .padding([12, 16])
        .size(14)
        .font(INTER)
        .style(theme::input);
    let can_add = !s.magnet_input.trim().is_empty();
    container(
        column![
            dialog_head(torust::i18n::tr("Add a download"), t(torust::i18n::tr("Torrents go to the torrent engine, other web links download directly"), 13.0, TEXT3).into()),
            input,
            row![
                pill_sm(Some(Icon::Folder), torust::i18n::tr("Browse .torrent…"), Some(Message::BrowseTorrent), theme::tonal, TEXT),
                pill_sm(Some(Icon::Copy), torust::i18n::tr("Paste"), Some(Message::PasteShortcut), theme::tonal, TEXT),
                hfill(),
                pill_sm(None, torust::i18n::tr("Cancel"), Some(Message::CloseAdd), theme::ghost, TEXT2),
                pill_sm(Some(Icon::Down), torust::i18n::tr("Add"), can_add.then_some(Message::SubmitMagnet), theme::primary, ON_ACCENT),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            t(
                torust::i18n::trf("Torrents show their files first, so you can pick what to get and where. Default folder: {}", &[&(short_dir(&s.prefs.download_dir.to_string_lossy()))]),
                12.5,
                TEXT3
            ),
        ]
        .spacing(18),
    )
    .padding(24)
    .width(560)
    .style(theme::modal)
    .into()
}

fn check_box<'a>(on: bool) -> El<'a> {
    check_tri(if on { Tri::On } else { Tri::Off })
}

/// A checkbox that can also show "some" (a dash), for folders. Ticked boxes
/// are a light fill with a black mark: selection stays neutral.
fn check_tri<'a>(v: Tri) -> El<'a> {
    let on = v != Tri::Off;
    let inner: El<'a> = match v {
        Tri::On => icon_w(Icon::Check, 12.0, BG, 3.0).into(),
        Tri::Partial => container(space()).width(8).height(2).style(theme::dot(BG)).into(),
        Tri::Off => space().into(),
    };
    container(center(inner)).width(18).height(18).style(theme::checkbox(on)).into()
}

fn confirm_dialog(c: &Confirm) -> El<'_> {
    let (title, body, action): (String, &str, &str) = match c.kind {
        ConfirmKind::Remove => (torust::i18n::trf("Remove “{}”?", &[&(clip(&c.name, 48))]), torust::i18n::tr("It leaves your lists and stops transferring."), torust::i18n::tr("Remove")),
        ConfirmKind::ClearHistory => {
            (torust::i18n::tr("Clear history?").into(), torust::i18n::tr("Finished items are forgotten and stop seeding. Files stay on disk."), torust::i18n::tr("Clear history"))
        }
    };
    let mut col = column![dialog_head(title, t(body, 13.5, TEXT2).into())].spacing(16);
    if c.kind == ConfirmKind::Remove {
        col = col.push(
            button(
                row![check_box(c.delete_files), t(torust::i18n::tr("Also delete the downloaded files"), 13.5, TEXT)]
                    .spacing(10)
                    .align_y(Alignment::Center),
            )
            .padding([6, 4])
            .style(theme::link_btn)
            .on_press(Message::ConfirmDeleteFiles(!c.delete_files)),
        );
    }
    col = col.push(
        row![
            hfill(),
            pill(None, torust::i18n::tr("Cancel"), Some(Message::ConfirmCancel), theme::ghost, TEXT2),
            pill(Some(Icon::Trash), action, Some(Message::ConfirmOk), theme::danger, Color::WHITE),
        ]
        .spacing(8),
    );
    container(col).padding(24).width(480).style(theme::modal).into()
}

/// "Refresh link": paste a new link for a direct download whose link expired.
fn refresh_dialog(r: &RefreshLink) -> El<'_> {
    let input = text_input("https://…", &r.url)
        .on_input(Message::RefreshUrl)
        .on_submit(Message::RefreshSubmit)
        .padding([12, 16])
        .size(14)
        .font(INTER)
        .style(theme::input);
    let mut col = column![
        dialog_head(
            torust::i18n::trf("New link for “{}”", &[&(clip(&r.name, 40))]),
            t(torust::i18n::tr("Paste a fresh link to the same file. If the server sends the same file, the download continues where it stopped; otherwise it starts over."), 13.0, TEXT3).into()
        ),
        input,
    ]
    .spacing(16);
    if let Some(e) = &r.error {
        col = col.push(row![icon_w(Icon::Alert, 14.0, RED_TEXT, 2.0), t(e, 13.0, RED_TEXT)].spacing(8).align_y(Alignment::Center));
    }
    col = col.push(
        row![
            hfill(),
            pill(None, torust::i18n::tr("Cancel"), Some(Message::RefreshCancel), theme::ghost, TEXT2),
            pill(Some(Icon::Link), torust::i18n::tr("Use link"), (!r.url.trim().is_empty()).then_some(Message::RefreshSubmit), theme::primary, ON_ACCENT),
        ]
        .spacing(8),
    );
    container(col).padding(24).width(540).style(theme::modal).into()
}

/// One torrent's own speed caps.
fn limit_dialog(e: &TorrentLimitEdit) -> El<'_> {
    let inp = |ph: &'static str, v: &str, f: fn(String) -> Message| -> El<'static> {
        text_input(ph, v).on_input(f).on_submit(Message::LimitSave).padding([11, 16]).size(14).font(INTER).style(theme::input).into()
    };
    let field = |label: &'static str, input: El<'static>| -> El<'static> { column![tm(label, 13.5, TEXT), input].spacing(8).width(FILL).into() };
    let mut col = column![
        dialog_head(
            torust::i18n::trf("Speed limit for “{}”", &[&(clip(&e.name, 40))]),
            t(torust::i18n::tr("Per second, e.g. 500KB or 5MB, on top of the global limits. Empty = no limit of its own. Changing it restarts the torrent; verified pieces are kept."), 13.0, TEXT3).into()
        ),
        row![field(torust::i18n::tr("Download"), inp(torust::i18n::tr("Unlimited"), &e.down, Message::LimitDown)), field("Upload", inp(torust::i18n::tr("Unlimited"), &e.up, Message::LimitUp))].spacing(16),
    ]
    .spacing(16);
    if let Some(err) = &e.error {
        col = col.push(row![icon_w(Icon::Alert, 14.0, RED_TEXT, 2.0), t(err, 13.0, RED_TEXT)].spacing(8).align_y(Alignment::Center));
    }
    col = col.push(
        row![hfill(), pill(None, torust::i18n::tr("Cancel"), Some(Message::LimitCancel), theme::ghost, TEXT2), pill(Some(Icon::Check), torust::i18n::tr("Save"), Some(Message::LimitSave), theme::primary, ON_ACCENT)]
            .spacing(8),
    );
    container(col).padding(24).width(500).style(theme::modal).into()
}

/// The countdown before the finish action (quit, sleep, shut down).
fn finish_dialog(f: &Finish) -> El<'_> {
    let doing = f.action.doing();
    let now = match f.action {
        FinishAction::Quit => torust::i18n::tr("Quit now"),
        FinishAction::Sleep => torust::i18n::tr("Sleep now"),
        FinishAction::Shutdown => torust::i18n::tr("Shut down now"),
        FinishAction::None => "OK",
    };
    let style: fn(&iced::Theme, button::Status) -> button::Style = if f.action == FinishAction::Shutdown { theme::danger } else { theme::tonal };
    let fg = if f.action == FinishAction::Shutdown { Color::WHITE } else { TEXT };
    container(
        column![
            dialog_head(torust::i18n::tr("All downloads finished"), t(format!("{doing} in {} s. Change this in Settings.", f.left), 13.5, TEXT2).into()),
            row![
                hfill(),
                pill(None, now, Some(Message::FinishNow), style, fg),
                pill(None, torust::i18n::tr("Cancel"), Some(Message::FinishCancel), theme::primary, ON_ACCENT),
            ]
            .spacing(8),
        ]
        .spacing(18),
    )
    .padding(24)
    .width(480)
    .style(theme::modal)
    .into()
}

// ---- sidebar & status bar -----------------------------------------------------------------

fn sidebar(s: &State, compact: bool) -> El<'_> {
    let nav = |ic: Icon, label: &'static str, v: View, count: Option<usize>| -> El<'_> {
        let on = s.view == v;
        if compact {
            let i = container(icon_w(ic, 20.0, if on { TEXT } else { TEXT2 }, 1.9)).center_x(FILL);
            return fx::sink(button(i).padding([11, 0]).width(FILL).style(theme::nav(on)).on_press(Message::Nav(v)));
        }
        let mut r = Row::new()
            .spacing(12)
            .align_y(Alignment::Center)
            .push(icon_w(ic, 18.0, if on { TEXT } else { TEXT3 }, 1.9))
            .push(one_line(label, 14.5, if on { TEXT } else { TEXT2 }, INTER_MEDIUM))
            .push(hfill());
        if let Some(n) = count.filter(|n| *n > 0) {
            r = r.push(one_line(n.to_string(), 13.0, TEXT3, INTER_MEDIUM));
        }
        fx::sink(button(r).padding([10, 12]).width(FILL).style(theme::nav(on)).on_press(Message::Nav(v)))
    };

    if compact {
        return container(
            column![
                container(logo(30.0)).center_x(FILL).padding(Padding { top: 2.0, bottom: 28.0, ..Padding::ZERO }),
                nav(Icon::Search, torust::i18n::tr("Search"), View::Search, None),
                nav(Icon::Down, "Downloads", View::Downloads, None),
                nav(Icon::Up, torust::i18n::tr("Seeding"), View::Seeding, None),
                nav(Icon::History, torust::i18n::tr("History"), View::History, None),
                gap(16.0),
                nav(Icon::Plug, torust::i18n::tr("Integration"), View::Integration, None),
                nav(Icon::Gear, torust::i18n::tr("Settings"), View::Settings, None),
            ]
            .spacing(2),
        )
        .padding(Padding { top: 22.0, right: 10.0, bottom: 14.0, left: 10.0 })
        .width(72)
        .height(FILL)
        .style(theme::sidebar)
        .into();
    }
    container(
        column![
            container(row![logo(30.0), text("torust").size(19).color(TEXT).font(INTER_SEMIBOLD)].spacing(10).align_y(Alignment::Center))
                .padding(Padding { top: 0.0, right: 0.0, bottom: 28.0, left: 8.0 }),
            nav(Icon::Search, torust::i18n::tr("Search"), View::Search, None),
            nav(Icon::Down, "Downloads", View::Downloads, Some(s.download_count())),
            nav(Icon::Up, torust::i18n::tr("Seeding"), View::Seeding, Some(s.seeding_count())),
            nav(Icon::History, torust::i18n::tr("History"), View::History, Some(s.history.len())),
            gap(16.0),
            nav(Icon::Plug, torust::i18n::tr("Integration"), View::Integration, None),
            nav(Icon::Gear, torust::i18n::tr("Settings"), View::Settings, None),
        ]
        .spacing(2),
    )
    .padding(Padding { top: 22.0, right: 14.0, bottom: 14.0, left: 14.0 })
    .width(212)
    .height(FILL)
    .style(theme::sidebar)
    .into()
}

/// The VPN binding as a shield and plain text (no outline).
fn vpn_badge(s: &State) -> El<'_> {
    match (&s.net.interface, s.net.online) {
        (Some(i), true) => row![icon_w(Icon::Shield, 14.0, TEXT3, 2.0), one_line("VPN", 13.0, TEXT2, INTER), one_line(i.clone(), 12.5, TEXT, MONO)]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        (Some(i), false) => row![icon_w(Icon::Alert, 14.0, RED_TEXT, 2.0), one_line(torust::i18n::trf("VPN {i} down", &[&i]), 13.0, RED_TEXT, INTER_MEDIUM)]
            .spacing(6)
            .align_y(Alignment::Center)
            .into(),
        (None, _) => row![icon_w(Icon::Shield, 14.0, TEXT3, 2.0), one_line(torust::i18n::tr("No VPN bound"), 13.0, TEXT3, INTER)].spacing(6).align_y(Alignment::Center).into(),
    }
}

fn status_bar(s: &State) -> El<'_> {
    let item = |ic: Icon, ic_c: Color, label: String, c: Color, font: Font| -> El<'_> {
        row![icon_w(ic, 14.0, ic_c, 2.0), one_line(label, 13.0, c, font)].spacing(7).align_y(Alignment::Center).into()
    };
    let engine: El<'_> = match &s.engine {
        EngineState::Starting => one_line(torust::i18n::tr("Starting engine…"), 13.0, TEXT3, INTER).into(),
        EngineState::Failed(_) => one_line(torust::i18n::tr("Engine offline"), 13.0, RED_TEXT, INTER_MEDIUM).into(),
        EngineState::Demo => space().into(),
        EngineState::Ready => match s.net.listen_port {
            Some(p) => one_line(torust::i18n::trf("Port {p}", &[&p]), 13.0, TEXT3, INTER).into(),
            None => space().into(),
        },
    };
    let free = s.disk.map(|(f, _)| format!("{} free", size(f))).unwrap_or_else(|| "—".into());
    container(
        row![
            item(Icon::Down, TEXT3, rate(s.total_down()), TEXT, INTER_MEDIUM),
            item(Icon::Up, TEAL, rate(s.total_up()), TEXT, INTER_MEDIUM),
            item(Icon::Peers, TEXT3, format!("{} peers", s.total_peers()), TEXT2, INTER),
            if s.http_active().0 > 0 { item(Icon::Link, TEXT3, format!("{} connections", s.http_active().1), TEXT2, INTER) } else { space().into() },
            item(Icon::Hdd, TEXT3, free, TEXT2, INTER),
            hfill(),
            alt_speed_toggle(s),
            engine,
            vpn_badge(s),
        ]
        .spacing(22)
        .align_y(Alignment::Center),
    )
    .padding([0, 22])
    .height(36)
    .width(FILL)
    .align_y(Vertical::Center)
    .style(theme::status_bar)
    .into()
}

// ---- downloads ------------------------------------------------------------------------------

/// The alternative speed limits switch ("turtle mode"): neutral when off,
/// bright when on, with the limits in force on hover.
fn alt_speed_toggle(s: &State) -> El<'_> {
    let on = s.bw.alt_active;
    let label = if on { torust::i18n::tr("Alt speed on") } else { torust::i18n::tr("Alt speed") };
    let b = button(
        row![icon_w(Icon::Bolt, 13.0, if on { TEXT } else { TEXT3 }, 2.0), one_line(label, 12.5, if on { TEXT } else { TEXT3 }, INTER_MEDIUM)]
            .spacing(6)
            .align_y(Alignment::Center),
    )
    .padding([3, 8])
    .style(theme::chip_btn(on))
    .on_press(Message::ToggleAltSpeed);
    let lim = |v: Option<u64>| v.map(rate).unwrap_or_else(|| "unlimited".into());
    let l = s.bw.limits;
    let tip = if on {
        torust::i18n::trf("Alternative limits on{}: ↓ {}, ↑ {}", &[&(if s.bw.scheduled { torust::i18n::tr(" (scheduled)") } else { "" }), &(lim(l.down)), &(lim(l.up))])
    } else {
        torust::i18n::trf("Normal limits: ↓ {}, ↑ {}. Click for the alternative limits", &[&(lim(l.down)), &(lim(l.up))])
    };
    let tip = container(t(tip, 12.5, TEXT)).padding([6, 10]).style(theme::raised_box(R_SM));
    iced::widget::tooltip(b, tip, iced::widget::tooltip::Position::Top).into()
}

/// "↓ 74 MB/s" / "↑ 1.9 MB/s" spans for a header line.
fn rate_spans<'a>(down: Option<u64>, up: Option<u64>) -> Vec<Span<'a, (), Font>> {
    let mut v = Vec::new();
    if let Some(d) = down {
        v.push(sp(format!("  ·  ↓ {}", rate(d)), TEXT2, INTER));
    }
    if let Some(u) = up {
        v.push(sp("  ·  ", TEXT2, INTER));
        v.push(sp(format!("↑ {}", rate(u)), TEAL, INTER));
    }
    v
}

fn downloads_view(s: &State, compact: bool) -> El<'_> {
    let downloading = s.count(DlFilter::Active);
    let queued = s.count(DlFilter::Queued);
    let paused = s.count(DlFilter::Paused);
    let failed = s.count(DlFilter::Failed);
    let mut spans: Vec<Span<'_, (), Font>> = Vec::new();
    if s.items.is_empty() && s.http.is_empty() {
        spans.push(sp(torust::i18n::tr("Nothing in the queue"), TEXT2, INTER));
    } else {
        // the filter counts below already say how many wait, pause or failed
        spans.push(sp(format!("{downloading} active"), TEXT2, INTER));
        spans.extend(rate_spans((downloading > 0).then(|| s.total_down()), (s.total_up() > 0).then(|| s.total_up())));
        if downloading == 0 {
            for (n, l) in [(queued, "queued"), (paused, "paused"), (failed, "failed")] {
                if n > 0 {
                    spans.push(sp(format!("  ·  {n} {l}"), TEXT2, INTER));
                }
            }
        }
    }
    let sub: El<'_> = rich_text(spans).size(14).into();

    let filters = segmented_sized(
        DlFilter::ALL.iter().map(|f| (*f, f.label().to_string(), Some(s.count(*f)), s.filter == *f)).collect(),
        Message::Filter,
        compact,
    );

    let starting = s.starting_rows();
    let list: El<'_> = if s.items.is_empty() && s.http.is_empty() && s.finishing.is_empty() && s.starting.is_empty() {
        empty_state(
            Icon::Down,
            torust::i18n::tr("Nothing downloading yet"),
            torust::i18n::tr("Search every source at once, paste a magnet or any download link with ⌘V, or drop a .torrent anywhere on this window."),
            Some(pill(Some(Icon::Search), torust::i18n::tr("Search torrents"), Some(Message::Nav(View::Search)), theme::tonal, TEXT).into()),
        )
    } else {
        let mut col = Column::new().spacing(12);
        let visible = s.visible_rows();
        if visible.is_empty() && starting.is_empty() {
            col = col.push(container(t(torust::i18n::tr("Nothing here with this filter."), 13.5, TEXT2)).padding(24));
        } else {
            let rows = starting
                .into_iter()
                .map(|p| (starting_card(s, p), false))
                .chain(visible.into_iter().map(|row| match row {
                    DlRow::Torrent(it) => (download_card(s, it), s.selected.as_deref() == Some(&it.id)),
                    DlRow::Http(h) => (http_card(s, h), s.selected.as_deref() == Some(&h.id)),
                }))
                .collect();
            col = col.push(list_box(rows, 44.0));
        }
        if !s.history.is_empty() {
            col = col.push(gap(8.0));
            col = col.push(
                row![
                    ts(torust::i18n::tr("Recently finished"), 14.0, TEXT2),
                    hfill(),
                    button(one_line(torust::i18n::tr("Show all in History"), 13.0, TEXT2, INTER_MEDIUM)).padding([4, 8]).style(theme::link_btn).on_press(Message::Nav(View::History)),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
            col = col.push(list_box(s.history.iter().take(3).map(|h| (history_row(s, h, false), false)).collect(), 44.0));
        }
        vscroll(container(col).padding(Padding { bottom: 24.0, ..Padding::ZERO })).height(FILL).into()
    };

    let toolbar: El<'_> = if compact {
        filters
    } else {
        row![filters, hfill(), one_line(torust::i18n::tr("Newest first"), 13.5, TEXT3, INTER)].align_y(Alignment::Center).into()
    };
    let center_col = column![header("Downloads", sub, Some(fab())), toolbar, list]
        .spacing(18)
        .padding(Padding { top: 26.0, right: 20.0, bottom: 0.0, left: 24.0 })
        .width(FILL);

    let right: El<'_> = match (s.selected_item(), s.selected_http()) {
        (Some(it), _) => inspector(s, it),
        (None, Some(h)) => http_inspector(s, h),
        (None, None) => return center_col.into(),
    };
    row![center_col, right].into()
}

/// The progress fill for a row or the inspector. Only the download being
/// looked at gets the accent.
fn status_fill(st: DownloadStatus, selected: bool) -> BarFill {
    match st {
        DownloadStatus::Downloading if selected => BarFill::Accent,
        DownloadStatus::Downloading => BarFill::Active,
        DownloadStatus::Paused | DownloadStatus::Queued => BarFill::Dim,
        DownloadStatus::Failed => BarFill::Error,
        DownloadStatus::Completed => BarFill::Done,
    }
}

/// "64%" in TEXT2 then the rest of the meta line in TEXT3, joined by " · ".
/// When the line is too wide, whole segments drop from the end (source,
/// then peers) instead of cutting one mid-word; only a first segment that
/// can't fit alone ends in "…".
fn meta_line<'a>(lead: Option<(String, Color)>, segs: Vec<String>, rest_c: Color) -> El<'a> {
    const FS: f32 = 13.0;
    container(responsive(move |avail| {
        // Inter's average advance, leaning wide (see `ell`)
        let budget = (avail.width / (FS * 0.55)).floor() as usize;
        let mut r = Row::new().align_y(Alignment::Center);
        let mut used = 0;
        if let Some((l, c)) = &lead {
            used = l.chars().count() + 1;
            r = r.push(one_line(l.clone(), FS, *c, INTER_MEDIUM));
        }
        let mut rest = String::new();
        for (i, seg) in segs.iter().enumerate() {
            let piece = if lead.is_some() || i > 0 { format!(" · {seg}") } else { seg.clone() };
            let n = piece.chars().count();
            if used + n > budget {
                if i == 0 {
                    rest = clip(&piece, budget.saturating_sub(used).max(4));
                }
                break;
            }
            used += n;
            rest.push_str(&piece);
        }
        El::from(r.push(one_line(rest, FS, rest_c, INTER)))
    }))
    .width(FILL)
    .height((FS * 1.35).ceil())
    .clip(true)
    .into()
}

/// The right-hand block of a running row: "18.0 MB/s" over "2m 1s left".
fn speed_block<'a>(speed: u64, eta: String, up: bool) -> El<'a> {
    let (n, u) = rate_parts(speed);
    let mut top = Row::new().spacing(3).align_y(Alignment::Center);
    if up {
        top = top.push(icon_w(Icon::Up, 13.0, TEAL, 2.2)).push(space().width(2));
    }
    top = top.push(one_line(n, 15.0, TEXT, INTER_SEMIBOLD)).push(one_line(u, 12.5, TEXT3, INTER_MEDIUM));
    let mut c = column![top].spacing(3).align_x(Alignment::End);
    if !up {
        c = c.push(one_line(if eta.is_empty() { "—".to_string() } else { format!("{eta} left") }, 13.0, TEXT3, INTER));
    }
    c.into()
}

/// One download row: kind glyph, name over meta, the trailing column (rate,
/// state or hover actions), and a thin bar along the bottom. `tint` is the
/// finish flash (0..1). A right press opens the row's menu.
#[allow(clippy::too_many_arguments)]
fn list_row<'a>(id: &'a str, selected: bool, kind: Icon, name: String, meta: El<'a>, trail: El<'a>, progress: Option<El<'a>>, tint: f32) -> El<'a> {
    let top = row![
        container(icon_w(kind, 16.0, TEXT3, 1.9)).padding(Padding { top: 2.0, ..Padding::ZERO }),
        column![ell(name, 15.0, TEXT, INTER_MEDIUM), meta].spacing(4).width(FILL),
        trail,
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    let mut c = column![top].spacing(12);
    if let Some(b) = progress {
        c = c.push(container(b).padding(Padding { left: 30.0, ..Padding::ZERO }));
    }
    let b = button(c).padding([14, 16]).width(FILL).style(theme::row_item_tint(selected, tint)).on_press(Message::Select(id.to_string()));
    mouse_area(b)
        .on_enter(Message::Hover(id.to_string()))
        .on_exit(Message::Unhover(id.to_string()))
        .on_right_press(Message::RowMenu(id.to_string()))
        .into()
}

/// A progress bar; with motion on it (the glint, the connecting sweep) it
/// is drawn on a canvas.
fn fx_bar<'a>(v: f32, fill: Color, girth: f32, glint: Option<f32>, sweep: Option<f32>) -> El<'a> {
    let v = v.clamp(0.0, 1.0);
    if glint.is_none() && sweep.is_none() {
        return progress_bar(0.0..=1.0, v).girth(girth).style(theme::bar_of(fill)).into();
    }
    canvas(graph::Bar { value: v, fill, glint, sweep, shimmer: None }).width(FILL).height(girth).into()
}

/// What a download's row shows in motion right now.
pub struct Live {
    pub glint: Option<f32>,
    pub sweep: Option<f32>,
    /// Started, no payload byte yet ("Connecting").
    pub connecting: bool,
    /// Seconds since it finished, while the finish shows.
    pub finish: Option<f32>,
}

pub fn live(s: &State, id: &str, active: bool, speed: u64) -> Live {
    let connecting = s.connecting(id, active);
    Live {
        glint: s.glint(id, active && speed > 0 && !connecting),
        sweep: (s.motion() && connecting).then(|| motion::sweep(s.secs())),
        connecting,
        finish: s.finished_age(id),
    }
}

/// The logo's network where the speed will be, while a download connects:
/// one spoke lit per connected peer, the center beating.
fn connecting_glyph<'a>(s: &State, peers: usize) -> El<'a> {
    let beat = if s.motion() { motion::beat(s.secs()) } else { 1.0 };
    let g = graph::Network { lit: peers.min(graph::SPOKES), beat };
    container(canvas(g).width(34).height(34)).width(TRAIL_DL).align_x(Horizontal::Right).into()
}

/// "Done" with the green check popping in.
fn finish_mark<'a>(age: f32) -> El<'a> {
    let pop = motion::overshoot(age / motion::POP_SECS);
    row![canvas(graph::Check { scale: pop }).width(18).height(18), one_line(torust::i18n::tr("Done"), 13.5, GREEN, INTER_MEDIUM)]
        .spacing(7)
        .align_y(Alignment::Center)
        .into()
}

/// "Connecting · 9 peers found" (peers found so far, connected or not).
fn found_text(n: u32) -> String {
    match n {
        0 => torust::i18n::tr("looking for peers").into(),
        1 => torust::i18n::tr("1 peer found").into(),
        n => format!("{n} peers found"),
    }
}

/// A torrent's own speed cap as a small tag: "↓ 2 MB/s ↑ 256 KB/s" (only
/// the directions it caps).
fn cap_tag<'a>(s: &State, id: &str) -> Option<El<'a>> {
    let l = s.torrent_limits.get(id).filter(|l| !l.is_unlimited())?;
    let mut parts = Vec::new();
    if let Some(d) = l.down {
        parts.push(format!("↓ {}", crate::prefs::format_rate(d)));
    }
    if let Some(u) = l.up {
        parts.push(format!("↑ {}", crate::prefs::format_rate(u)));
    }
    Some(container(one_line(parts.join("  "), 11.5, TEXT2, INTER_MEDIUM)).padding([2, 7]).style(theme::tag).into())
}

/// Width of the trailing column in Downloads (a rate block; two actions fit).
const TRAIL_DL: f32 = 110.0;
/// Width of the trailing column in Seeding and History (four actions).
const TRAIL_WIDE: f32 = 4.0 * 32.0 + 3.0 * 6.0;
/// Seeding rows have a fifth action (Recheck).
const TRAIL_SEED: f32 = 5.0 * 32.0 + 4.0 * 6.0;

/// An icon button with a short label on hover.
fn with_tip<'a>(b: El<'a>, tip: &'a str) -> El<'a> {
    let tip = container(t(tip, 12.5, TEXT)).padding([6, 10]).style(theme::raised_box(R_SM));
    iced::widget::tooltip(b, tip, iced::widget::tooltip::Position::Bottom).into()
}

/// A row's trailing column: its rate, state or time, swapped for the row's
/// actions while the pointer is over it. It ends at the row padding in every
/// list (no empty action slot beside it) and keeps one width, so names never
/// re-clip on hover.
fn trailing<'a>(show: bool, right: El<'a>, buttons: Vec<El<'a>>, w: f32) -> El<'a> {
    let inner: El<'a> = if show { Row::with_children(buttons).spacing(6).align_y(Alignment::Center).into() } else { right };
    container(inner).width(w).align_x(Horizontal::Right).into()
}

fn download_card<'a>(s: &'a State, it: &'a QueueItem) -> El<'a> {
    let selected = s.selected.as_deref() == Some(&it.id);
    let failed = it.status == DownloadStatus::Failed;
    let active = it.status == DownloadStatus::Downloading;
    let lv = live(s, &it.id, active, it.speed);
    // the drawn percent follows the eased bar
    let pct = (s.shown_progress(it).min(it.progress as f32) * 100.0).floor() as u32;
    let source = it.source.as_deref().map(|x| s.source_label(x));

    // segments in the order they give way when the row is narrow
    let with_src = |mut v: Vec<String>| {
        v.extend(source.clone());
        v
    };
    let of = of_size(it.downloaded_bytes, it.total_bytes);
    let meta = match it.status {
        DownloadStatus::Failed => meta_line(
            Some((clip(it.error.as_deref().unwrap_or(torust::i18n::tr("Failed")), 40), RED_TEXT)),
            with_src(vec![format!("{pct}% done"), of]),
            TEXT3,
        ),
        DownloadStatus::Queued => meta_line(None, with_src(vec![size(it.total_bytes), torust::i18n::tr("starts when a slot frees up").into()]), TEXT3),
        DownloadStatus::Paused => meta_line(Some((format!("{pct}%"), TEXT2)), with_src(vec![of]), TEXT3),
        DownloadStatus::Completed => meta_line(None, with_src(vec![size(it.total_bytes)]), TEXT3),
        DownloadStatus::Downloading if lv.connecting => {
            let found = found_text(s.shown_found(&it.id, it.peers_found));
            let rest = if it.total_bytes > 0 { of } else { torust::i18n::tr("fetching metadata").into() };
            meta_line(Some((torust::i18n::tr("Connecting").into(), TEXT2)), with_src(vec![found, rest]), TEXT3)
        }
        DownloadStatus::Downloading => {
            if it.total_bytes > 0 {
                meta_line(Some((format!("{pct}%"), TEXT2)), with_src(vec![of, format!("{} peers", it.peers)]), TEXT3)
            } else {
                meta_line(None, with_src(vec![torust::i18n::tr("Fetching metadata…").into(), format!("{} peers", it.peers)]), TEXT3)
            }
        }
    };
    let meta = match cap_tag(s, &it.id) {
        Some(tag) => row![meta, tag].spacing(8).align_y(Alignment::Center).into(),
        None => meta,
    };

    let right: El<'a> = match it.status {
        _ if lv.finish.is_some() => finish_mark(lv.finish.unwrap_or(0.0)),
        DownloadStatus::Downloading if lv.connecting => connecting_glyph(s, it.peers as usize),
        DownloadStatus::Downloading => container(speed_block(s.shown_speed(&it.id, it.speed), format_eta_short(s.shown_eta(&it.id, it.eta)), false))
            .width(110)
            .align_x(Horizontal::Right)
            .into(),
        DownloadStatus::Queued => state_word(torust::i18n::tr("Queued"), TEXT2, Mark::Ring),
        DownloadStatus::Paused => state_word(torust::i18n::tr("Paused"), TEXT2, Mark::Icon(Icon::Pause)),
        DownloadStatus::Completed => state_word(torust::i18n::tr("Done"), GREEN, Mark::Dot),
        // a failed row keeps its fixes in view, hovered or not
        DownloadStatus::Failed => row![
            state_word(torust::i18n::tr("Failed"), RED_TEXT, Mark::Dot),
            pill_sm(Some(Icon::Refresh), torust::i18n::tr("Retry"), Some(Message::Retry(it.id.clone())), theme::tonal, TEXT),
            icon_button(Icon::Trash, Message::AskRemove(it.id.clone()), false),
        ]
        .spacing(10)
        .align_y(Alignment::Center)
        .into(),
    };

    let trail = if failed || lv.finish.is_some() {
        right
    } else {
        let mut acts: Vec<El<'a>> = Vec::new();
        match it.status {
            DownloadStatus::Downloading | DownloadStatus::Queued => acts.push(icon_button(Icon::Pause, Message::Pause(it.id.clone()), false)),
            DownloadStatus::Paused => acts.push(icon_button(Icon::Play, Message::Resume(it.id.clone()), false)),
            _ => {}
        }
        acts.push(icon_button(Icon::Trash, Message::AskRemove(it.id.clone()), false));
        trailing(s.hovered.as_deref() == Some(&it.id), right, acts, TRAIL_DL)
    };
    let (progress, tint) = match lv.finish {
        Some(age) => (Some(fx_bar(s.shown_progress(it), GREEN, 4.0, None, None)), motion::flash(age)),
        None => {
            let bar = (it.status != DownloadStatus::Completed)
                .then(|| fx_bar(s.shown_progress(it), fill_color(status_fill(it.status, selected)), 4.0, lv.glint, lv.sweep));
            (bar, 0.0)
        }
    };
    list_row(&it.id, selected, Icon::Magnet, it.name.clone(), meta, trail, progress, tint)
}

/// A download just asked for: its name, "Starting…" and a shimmering bar,
/// sliding in at the top until its real row takes its place.
fn starting_card<'a>(s: &'a State, p: &'a Starting) -> El<'a> {
    let m = s.motion();
    let phase = m.then(|| motion::shimmer(s.secs()));
    let meta = meta_line(Some((torust::i18n::tr("Starting…").into(), TEXT2)), vec![if p.http { torust::i18n::tr("direct download").into() } else { torust::i18n::tr("adding to the queue").into() }], TEXT3);
    let skel = |w: f32, h: f32| -> El<'a> { canvas(graph::Skeleton { phase }).width(w).height(h).into() };
    let trail = container(column![skel(64.0, 12.0), skel(44.0, 10.0)].spacing(8).align_x(Alignment::End)).width(TRAIL_DL).align_x(Horizontal::Right);
    let bar: El<'a> = match phase {
        Some(_) => canvas(graph::Bar { value: 0.0, fill: TRACK, glint: None, sweep: None, shimmer: phase }).width(FILL).height(4).into(),
        None => fx_bar(0.0, TRACK, 4.0, None, None),
    };
    let top = row![
        container(icon_w(if p.http { Icon::Link } else { Icon::Magnet }, 16.0, TEXT3, 1.9)).padding(Padding { top: 2.0, ..Padding::ZERO }),
        column![ell(p.name.clone(), 15.0, TEXT2, INTER_MEDIUM), meta].spacing(4).width(FILL),
        trail,
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    let row: El<'a> = container(column![top, container(bar).padding(Padding { left: 30.0, ..Padding::ZERO })].spacing(12)).padding([14, 16]).width(FILL).into();
    let age = s.now.saturating_duration_since(p.at).as_secs_f32();
    match m {
        true if age < motion::SLIDE_SECS => {
            let (dy, cover) = motion::slide(age);
            fx::slide(row, dy, cover, SURFACE)
        }
        _ => row,
    }
}

fn status_word<'a>(st: DownloadStatus) -> El<'a> {
    match st {
        DownloadStatus::Downloading => state_word(torust::i18n::tr("Downloading"), TEXT2, Mark::Dot),
        DownloadStatus::Queued => state_word(torust::i18n::tr("Queued"), TEXT2, Mark::Ring),
        DownloadStatus::Paused => state_word(torust::i18n::tr("Paused"), TEXT2, Mark::Icon(Icon::Pause)),
        DownloadStatus::Completed => state_word(torust::i18n::tr("Completed"), GREEN, Mark::Dot),
        DownloadStatus::Failed => state_word(torust::i18n::tr("Failed"), RED_TEXT, Mark::Dot),
    }
}

fn kv<'a>(k: &'a str, v: El<'a>) -> El<'a> {
    row![t(k, 13.5, TEXT3), hfill(), v].spacing(12).align_y(Alignment::Center).height(34).into()
}

/// Key/value rows with hairlines between them, no backgrounds.
fn kv_list<'a>(rows: Vec<El<'a>>) -> El<'a> {
    let mut c = Column::new();
    for (i, r) in rows.into_iter().enumerate() {
        if i > 0 {
            c = c.push(hline());
        }
        c = c.push(r);
    }
    c.into()
}

fn kv_text<'a>(s: impl Into<String>) -> El<'a> {
    one_line(s.into(), 13.5, TEXT, INTER_MEDIUM).into()
}

/// The inspector's speed chart with its header ("Down 18 MB/s", range) and axis.
fn speed_chart<'a>(s: &'a State, id: &str, now: u64) -> El<'a> {
    let samples = s.graph(id);
    let g = SpeedGraph { samples, span: s.range.samples() };
    let max = g.max();
    let ranges = segmented_on(
        [GraphRange::M1, GraphRange::M10, GraphRange::H1].iter().map(|r| (*r, r.label().to_string(), None, s.range == *r)).collect(),
        Message::Range,
        true,
        BG,
    );
    let range_label = match s.range {
        GraphRange::M1 => torust::i18n::tr("1 min ago"),
        GraphRange::M10 => torust::i18n::tr("10 min ago"),
        GraphRange::H1 => torust::i18n::tr("1 hr ago"),
    };
    column![
        row![t(torust::i18n::tr("Down"), 13.5, TEXT2), ts(rate(now), 13.5, TEXT), hfill(), ranges].spacing(6).align_y(Alignment::Center),
        canvas(g).width(FILL).height(112),
        row![t(range_label, 11.5, TEXT3), hfill(), t(torust::i18n::trf("peak {}", &[&(rate(max as u64))]), 11.5, TEXT3), hfill(), t("now", 11.5, TEXT3)],
    ]
    .spacing(8)
    .into()
}

/// The right-hand panel: a rounded surface with a margin to the window edge.
fn side_panel<'a>(body: El<'a>, width: f32) -> El<'a> {
    container(
        container(vscroll(container(body).padding(Padding { bottom: 20.0, right: 12.0, ..Padding::ZERO })))
            .padding(Padding { top: 18.0, right: 6.0, bottom: 0.0, left: 20.0 })
            .width(FILL)
            .height(FILL)
            .style(theme::panel),
    )
    .padding(Padding { top: 12.0, right: 12.0, bottom: 0.0, left: 4.0 })
    .width(width + 16.0)
    .height(FILL)
    .into()
}

fn inspector<'a>(s: &'a State, it: &'a QueueItem) -> El<'a> {
    let active = it.status == DownloadStatus::Downloading;
    let lv = live(s, &it.id, active, it.speed);
    let pct = (s.shown_progress(it).min(it.progress as f32) * 100.0).floor() as u32;
    let eta = format_eta_short(s.shown_eta(&it.id, it.eta));
    let mut of = of_size(it.downloaded_bytes, it.total_bytes);
    if lv.connecting {
        of = torust::i18n::trf("Connecting · {}", &[&(found_text(s.shown_found(&it.id, it.peers_found)))]);
    } else if active && !eta.is_empty() {
        of = format!("{of} · {eta} left");
    }
    let trackers = torust::sources::magnet::parse_input(&it.magnet).map(|m| m.trackers).unwrap_or_default();
    let tabs = segments(
        vec![
            (
                InspTab::Files,
                torust::i18n::tr("Files").to_string(),
                // the read list counts every file, skipped ones too, so the
                // tab agrees with the "N files · M skipped" line under it
                s.files.as_ref().filter(|f| f.id == it.id).and_then(|f| f.list.as_ref()).map(|l| l.total).or(it.files.map(|n| n as usize)),
                s.tab == InspTab::Files,
            ),
            (InspTab::Peers, "Peers".to_string(), Some(it.peers as usize), s.tab == InspTab::Peers),
            (InspTab::Trackers, "Trackers".to_string(), Some(trackers.len()), s.tab == InspTab::Trackers),
            (InspTab::Speed, torust::i18n::tr("Speed").to_string(), None, s.tab == InspTab::Speed),
        ],
        Message::Tab,
        true,
        BG,
        true,
    );

    let tab_body: El<'a> = match s.tab {
        InspTab::Speed => speed_chart(s, &it.id, s.shown_speed(&it.id, it.speed)),
        InspTab::Files => files::files_body(s, it, fill_color(status_fill(it.status, true)), lv.glint),
        InspTab::Peers => kv_list(vec![
            kv(torust::i18n::tr("Connected"), row![health_bars(it.peers), kv_text(it.peers.to_string())].spacing(8).align_y(Alignment::Center).into()),
            kv(torust::i18n::tr("Listen port"), kv_text(s.net.listen_port.map(|p| p.to_string()).unwrap_or_else(|| "—".into()))),
            kv(torust::i18n::tr("Bound to"), kv_text(s.net.interface.clone().unwrap_or_else(|| torust::i18n::tr("any interface").into()))),
        ]),
        InspTab::Trackers => {
            let mut c = Column::new().spacing(8);
            if trackers.is_empty() {
                c = c.push(t(torust::i18n::tr("DHT only: this magnet lists no trackers."), 13.0, TEXT2));
            }
            for tr in trackers.iter().take(12) {
                c = c.push(
                    row![container(space()).width(5).height(5).style(theme::dot(TEXT3)), one_line(clip(tr, 40), 11.5, TEXT2, MONO)]
                        .spacing(8)
                        .align_y(Alignment::Center),
                );
            }
            c.into()
        }
    };

    let hash_short = if it.id.len() > 12 { format!("{}…{}", &it.id[..6], &it.id[it.id.len() - 4..]) } else { it.id.clone() };
    let mut actions = Row::new().spacing(6);
    match it.status {
        DownloadStatus::Downloading | DownloadStatus::Queued => {
            actions = actions.push(pill_sm(Some(Icon::Pause), torust::i18n::tr("Pause"), Some(Message::Pause(it.id.clone())), theme::tonal, TEXT))
        }
        DownloadStatus::Paused => actions = actions.push(pill_sm(Some(Icon::Play), torust::i18n::tr("Resume"), Some(Message::Resume(it.id.clone())), theme::tonal, TEXT)),
        DownloadStatus::Failed => actions = actions.push(pill_sm(Some(Icon::Refresh), torust::i18n::tr("Retry"), Some(Message::Retry(it.id.clone())), theme::tonal, TEXT)),
        DownloadStatus::Completed => {}
    }
    actions = actions
        .push(pill_sm(Some(Icon::Folder), torust::i18n::tr("Open folder"), Some(Message::OpenFolder(it.dir.clone())), theme::tonal, TEXT))
        .push(icon_button_sized(Icon::Copy, Message::CopyMagnet(it.magnet.clone()), false, 30.0));
    if it.status != DownloadStatus::Completed {
        actions = actions.push(with_tip(
            icon_button_sized(Icon::Hdd, Message::Recheck(it.id.clone()), false, 30.0),
            torust::i18n::tr("Recheck files: hash every piece on disk again"),
        ));
    }
    let source = it.source.as_deref().map(|x| s.source_label(x));
    let mut facts = Vec::new();
    if s.tab == InspTab::Speed {
        // the chart's summary heads the facts, on the same 34 px rhythm
        let samples = s.graph(&it.id);
        let avg = if samples.is_empty() { 0.0 } else { samples.iter().sum::<f32>() / samples.len() as f32 };
        facts.push(kv(torust::i18n::tr("Average down"), kv_text(rate(avg as u64))));
    }
    facts.extend([
        kv(torust::i18n::tr("Download"), kv_text(rate(s.shown_speed(&it.id, it.speed)))),
        kv("Peers", kv_text(it.peers.to_string())),
        kv(torust::i18n::tr("Size"), kv_text(size(it.total_bytes))),
    ]);
    if let Some(src) = source {
        facts.push(kv(torust::i18n::tr("Source"), kv_text(src)));
    }
    facts.push(kv(torust::i18n::tr("Saved to"), kv_text(clip(&short_dir(&it.dir), 26))));
    let lim = s.torrent_limits.get(&it.id).copied().unwrap_or_default();
    let lim_text = if lim.is_unlimited() {
        torust::i18n::tr("Global limits").to_string()
    } else {
        let r = |v: Option<u64>| v.map(rate).unwrap_or_else(|| "any".into());
        format!("↓ {}  ↑ {}", r(lim.down), r(lim.up))
    };
    facts.push(kv(
        torust::i18n::tr("Speed limit"),
        button(row![one_line(lim_text, 13.0, TEXT, INTER), one_line(torust::i18n::tr("Edit"), 12.5, TEXT3, INTER_MEDIUM)].spacing(8).align_y(Alignment::Center))
            .padding(0)
            .style(theme::link_btn)
            .on_press(Message::AskTorrentLimits(it.id.clone()))
            .into(),
    ));
    facts.push(kv("Info hash", one_line(hash_short, 12.0, TEXT2, MONO).into()));

    let body = column![
        row![status_word(it.status), hfill(), icon_button(Icon::X, Message::CloseInspector, false)].align_y(Alignment::Center),
        column![
            t(&it.name, 17.0, TEXT).font(INTER_SEMIBOLD).wrapping(Wrapping::WordOrGlyph),
            row![ts(format!("{pct}%"), 28.0, TEXT), t(of, 13.0, TEXT2)].spacing(10).align_y(Alignment::End),
            fx_bar(s.shown_progress(it), fill_color(status_fill(it.status, true)), 6.0, lv.glint, lv.sweep),
        ]
        .spacing(12),
        actions.align_y(Alignment::Center).wrap().vertical_spacing(8.0),
        tabs,
        tab_body,
        kv_list(facts),
    ]
    .spacing(18);
    side_panel(body.into(), INSPECTOR_W)
}

// ---- search ----------------------------------------------------------------------------------

/// Name widths (%) of the result placeholders shown until the first results.
const RESULT_SKELETON: [u16; 7] = [62, 48, 70, 41, 55, 66, 38];

/// Placeholder result rows, shimmering while the first sources answer.
fn search_skeleton(s: &State) -> El<'_> {
    let phase = s.motion().then(|| motion::shimmer(s.secs()));
    let bar = |w: Length, h: f32| canvas(graph::Skeleton { phase }).width(w).height(h);
    let rows = RESULT_SKELETON.iter().map(|&pct| {
        (
            El::from(
                row![
                    container(space()).width(16).height(16).style(theme::skeleton_box),
                    column![row![bar(Length::FillPortion(pct), 11.0), space().width(Length::FillPortion(100 - pct))], bar(Length::Fixed(120.0), 9.0)]
                        .spacing(9)
                        .width(FILL),
                    bar(Length::Fixed(56.0), 10.0),
                    bar(Length::Fixed(40.0), 10.0),
                ]
                .spacing(16)
                .align_y(Alignment::Center)
                .padding([14, 16]),
            ),
            false,
        )
    });
    list_box(rows.collect(), 44.0)
}

/// Query matches stand out by weight and contrast (`hit`), the rest is `base`.
fn highlight<'a>(name: &str, query: &str, base: Color, hit: Color) -> El<'a> {
    let name = clip(name, 64);
    // Separate text runs, not rich_text: rich spans inside one hyphenated
    // word inherit the first span's color in iced 0.14.
    let mut spans: Vec<El<'a>> = Vec::new();
    let q = query.trim().to_lowercase();
    let lower = name.to_lowercase();
    let tokens: Vec<&str> = q.split_whitespace().filter(|w| w.len() >= 2).collect();
    // byte ranges (on the lowercase copy; only ASCII-safe boundaries are used)
    let mut marks: Vec<(usize, usize)> = Vec::new();
    if lower.len() == name.len() {
        for tok in tokens {
            let mut from = 0;
            while let Some(p) = lower[from..].find(tok) {
                marks.push((from + p, from + p + tok.len()));
                from += p + tok.len();
            }
        }
    }
    marks.sort();
    let mut pos = 0;
    for (a, b) in marks {
        if a < pos || !name.is_char_boundary(a) || !name.is_char_boundary(b) {
            continue;
        }
        if a > pos {
            spans.push(one_line(name[pos..a].to_string(), 13.5, base, INTER_MEDIUM).into());
        }
        spans.push(one_line(name[a..b].to_string(), 13.5, hit, INTER_SEMIBOLD).into());
        pos = b;
    }
    if pos < name.len() {
        spans.push(one_line(name[pos..].to_string(), 13.5, base, INTER_MEDIUM).into());
    }
    Row::with_children(spans).into()
}

/// Seeders read in TEXT; zero is red only when the source reports seeders
/// (a dead torrent), otherwise there is no number to show.
fn seeders_color(r: &TorrentResult, reports: bool) -> Option<Color> {
    if !reports {
        return None;
    }
    Some(if r.seeders == 0 { RED_TEXT } else { TEXT })
}

fn search_view(s: &State, compact: bool) -> El<'_> {
    let qbox = row![
        text_input(torust::i18n::tr("Search movies, shows, anime, games, Linux ISOs…"), &s.query)
            .on_input(Message::QueryChanged)
            .on_submit(Message::SubmitSearch)
            .padding([13, 18])
            .size(15)
            .font(INTER)
            .style(theme::search_input),
        fx::sink(pill_button(Some(Icon::Search), torust::i18n::tr("Search"), Some(Message::SubmitSearch), theme::tonal, TEXT).padding([13, 18])),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let cats = segmented_sized(
        std::iter::once(None)
            .chain(SourceGroup::ORDER.iter().map(|g| Some(*g)))
            .map(|c| {
                let label = c.map(|g| g.label()).unwrap_or(torust::i18n::tr("All")).to_string();
                let n = s.searched.as_ref().map(|_| s.category_count(c));
                (c, label, n, s.category == c)
            })
            .collect(),
        Message::Category,
        compact,
    );

    let mut chips = Row::new().spacing(6).align_y(Alignment::Center);
    if !s.sources.is_empty() {
        chips = chips.push(container(one_line(torust::i18n::tr("Sources"), 13.0, TEXT3, INTER)).padding(Padding { right: 4.0, ..Padding::ZERO }));
    }
    for src in &s.sources {
        let on = !s.hidden_sources.contains(&src.id);
        let label = src.label.clone();
        let (inner, style): (El<'_>, Box<dyn Fn(&iced::Theme, button::Status) -> button::Style>) = match &src.status {
            SourceStatus::Ok(n) => (
                row![one_line(label, 12.5, if on { TEXT } else { TEXT3 }, INTER_MEDIUM), one_line(n.to_string(), 12.5, TEXT3, INTER)]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .into(),
                Box::new(theme::chip_btn(on)),
            ),
            SourceStatus::Pending => (
                row![one_line(label, 12.5, TEXT2, INTER_MEDIUM), one_line("…", 12.5, TEXT3, INTER)].spacing(6).align_y(Alignment::Center).into(),
                Box::new(theme::chip_btn(on)),
            ),
            SourceStatus::Offline(_) => (
                row![icon_w(Icon::Refresh, 11.0, RED_TEXT, 2.2), one_line(label, 12.5, RED_TEXT, INTER_MEDIUM), one_line("offline", 12.5, alpha(RED_TEXT, 0.75), INTER)]
                    .spacing(6)
                    .align_y(Alignment::Center)
                    .into(),
                Box::new(theme::chip_err),
            ),
        };
        chips = chips.push(button(inner).padding([5, 10]).style(style).on_press(Message::ToggleSource(src.id.clone())));
    }
    let visible = s.visible_results();
    let count: El<'_> = if s.searching {
        one_line(torust::i18n::trf("Searching… {} so far", &[&(visible.len())]), 13.5, TEXT2, INTER_MEDIUM).into()
    } else if s.searched.is_some() {
        one_line(format!("{} results", visible.len()), 13.5, TEXT, INTER_SEMIBOLD).into()
    } else {
        space().into()
    };
    // chips wrap onto a second line rather than push the count off the edge
    let meta = row![container(chips.wrap().vertical_spacing(6.0)).width(FILL), count].spacing(12).align_y(Alignment::Center);

    let table: El<'_> = if s.source_info.is_empty() {
        let (title, body) = no_sources_text();
        let action: El<'_> = pill(Some(Icon::Plus), torust::i18n::tr("Paste a magnet"), Some(Message::OpenAdd), theme::tonal, TEXT).into();
        container(empty_state(Icon::Search, title, body, Some(action))).width(FILL).height(FILL).style(theme::card).into()
    } else if s.searched.is_none() {
        let action: El<'_> = if s.prefs.recent.is_empty() {
            pill(Some(Icon::Plus), torust::i18n::tr("Paste a magnet"), Some(Message::OpenAdd), theme::tonal, TEXT).into()
        } else {
            let mut pills = Row::new().spacing(6);
            for q in s.prefs.recent.iter().take(4) {
                pills = pills.push(
                    button(one_line(clip(q, 22), 13.0, TEXT2, INTER_MEDIUM)).padding([6, 12]).style(theme::chip_btn(true)).on_press(Message::RecentSearch(q.clone())),
                );
            }
            container(pills.wrap()).center_x(FILL).into()
        };
        container(empty_state(
            Icon::Search,
            torust::i18n::tr("Search every source at once"),
            torust::i18n::tr("Movies, TV, anime and games from all your sources, merged and ranked by health. Press Enter to search, or paste a magnet with ⌘V."),
            Some(action),
        ))
        .width(FILL)
        .height(FILL)
        .style(theme::card)
        .into()
    } else if s.searching && s.results.is_empty() {
        search_skeleton(s)
    } else if visible.is_empty() {
        let (title, body) = if s.searching {
            (torust::i18n::tr("Searching…"), torust::i18n::tr("Results stream in as each source answers."))
        } else {
            (torust::i18n::tr("No results"), torust::i18n::tr("Try fewer words, another category, or check the offline sources."))
        };
        container(empty_state(Icon::Search, title, body, None)).width(FILL).height(FILL).style(theme::card).into()
    } else {
        results_table(s, visible, compact)
    };

    let center_col = column![qbox, cats, meta, table]
        .spacing(16)
        .padding(Padding { top: 26.0, right: 20.0, bottom: 16.0, left: 24.0 })
        .width(FILL);

    let show_recent = !compact && !s.prefs.recent.is_empty() && s.searched.is_some();
    if s.marked.is_empty() && !show_recent {
        return center_col.into();
    }
    let mut right = Column::new().spacing(20);
    if !s.marked.is_empty() {
        right = right.push(batch_tray(s));
    }
    if show_recent {
        let mut pills = Row::new().spacing(6);
        for q in s.prefs.recent.iter().take(6) {
            pills = pills.push(
                button(one_line(clip(q, 22), 12.5, TEXT2, INTER_MEDIUM)).padding([5, 10]).style(theme::chip_btn(true)).on_press(Message::RecentSearch(q.clone())),
            );
        }
        right = right.push(column![ts(torust::i18n::tr("Recent searches"), 13.5, TEXT2), pills.wrap().vertical_spacing(6.0)].spacing(10));
    }
    let right_col = container(vscroll(right)).padding(Padding { top: 26.0, right: 16.0, bottom: 20.0, left: 0.0 }).width(280).height(FILL);
    row![center_col, right_col].into()
}

/// `compact` (narrow window) drops the Source column so names keep their room.
fn results_table<'a>(s: &'a State, rows: Vec<&'a TorrentResult>, compact: bool) -> El<'a> {
    // Source labels are short (TPB, Nyaa, EZTV, FitGirl): a narrow column
    // leaves the room to the name
    let src_w = if compact { 0.0 } else { 56.0 };
    // numeric columns, with a wider gap than the text columns
    let (size_w, seed_w, leech_w, age_w, num_gap) = (64.0, 74.0, 48.0, 40.0, 12.0);
    let (key, desc) = s.sort;
    let head = |label: &'a str, k: SortKey, w: Length, right: bool| -> El<'a> {
        let on = key == k;
        let mut r = Row::new().spacing(3).align_y(Alignment::Center).push(one_line(label, 12.5, if on { TEXT } else { TEXT3 }, INTER_MEDIUM));
        if on {
            r = r.push(
                icon_w(Icon::Caret, 12.0, TEXT, 2.2).rotation(iced::Rotation::Floating(if desc { 0.0 } else { std::f32::consts::PI }.into())),
            );
        }
        let b = button(r).padding([2, 0]).style(theme::link_btn).on_press(Message::SortBy(k));
        container(b).width(w).align_x(if right { Horizontal::Right } else { Horizontal::Left }).into()
    };
    let header = container(
        row![
            space().width(30),
            head(torust::i18n::tr("Name"), SortKey::Name, FILL, false),
            container(one_line(torust::i18n::tr("Source"), 12.5, TEXT3, INTER_MEDIUM)).width(src_w).clip(true),
            row![
                head(torust::i18n::tr("Size"), SortKey::Size, Length::Fixed(size_w), true),
                head(torust::i18n::tr("Seeders"), SortKey::Seeders, Length::Fixed(seed_w), true),
                head(torust::i18n::tr("Leech"), SortKey::Leechers, Length::Fixed(leech_w), true),
                head(torust::i18n::tr("Age"), SortKey::Age, Length::Fixed(age_w), true),
            ]
            .spacing(num_gap),
            space().width(66),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    // left = list inset 6 + row padding 12 + line 6; right = row padding 12
    // (rows use a floating scrollbar, so no rail shifts them)
    .padding(Padding { top: 14.0, bottom: 12.0, left: 24.0, right: 18.0 });

    let query = s.searched.clone().unwrap_or_default();
    let mut col = Column::new().spacing(2);
    for r in rows {
        let marked = s.is_marked(&r.info_hash);
        let reports = !matches!(r.source.as_str(), "fitgirl" | "subsplease");
        let dead = reports && r.seeders == 0;
        let (rest, hit) = if dead { (TEXT3, TEXT2) } else { (TEXT2, TEXT) };
        let mut name = Row::new().spacing(10).align_y(Alignment::Center).push({
            // iced has no text-overflow: shorten to the width the name
            // really gets (semibold hits run wider, hence 0.56 em)
            let (nm, q) = (r.name.clone(), query.clone());
            container(responsive(move |avail| {
                let max = ((avail.width / (13.5 * 0.56)).floor() as usize).max(4);
                highlight(&clip(&nm, max), &q, rest, hit)
            }))
            .width(FILL)
            .height(19)
            .clip(true)
        });
        if dead && !compact {
            name = name.push(one_line(torust::i18n::tr("No seeders"), 12.5, RED_TEXT, INTER));
        }
        let name: El<'a> = match s.also.get(&r.info_hash).filter(|n| **n > 0) {
            Some(n) => column![name, one_line(torust::i18n::trf("also on {n} more source{}", &[&n, &(if *n == 1 { "" } else { "s" })]), 12.0, TEXT3, INTER)].spacing(3).into(),
            None => name.into(),
        };
        let seeds: El<'a> = match seeders_color(r, reports) {
            Some(c) => one_line(thousands(r.seeders as u64), 13.0, c, INTER_MEDIUM).into(),
            None => one_line("—", 13.0, TEXT3, INTER).into(),
        };
        let cell = |e: El<'a>, w: f32| -> El<'a> { container(e).width(w).align_x(Horizontal::Right).into() };
        let line = row![
            check_box(marked),
            container(name).width(FILL).clip(true),
            container(one_line(clip(&s.source_label(&r.source), 8), 13.0, TEXT3, INTER)).width(src_w).clip(true),
            row![
                cell(one_line(size(r.size_bytes), 13.0, TEXT2, INTER).into(), size_w),
                cell(seeds, seed_w),
                cell(one_line(if reports { r.leechers.to_string() } else { "—".into() }, 13.0, TEXT2, INTER).into(), leech_w),
                cell(one_line(age(r.added), 13.0, TEXT2, INTER).into(), age_w),
            ]
            .spacing(num_gap),
            if marked { result_actions(r) } else { El::from(space().width(66)) },
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let line = container(line).padding(Padding { left: 6.0, ..Padding::ZERO });
        let row_btn = button(line).padding([7, 12]).width(FILL).style(theme::row_btn(marked)).on_press(Message::ToggleMark(r.info_hash.clone()));
        // Unmarked rows show their actions under the pointer, drawn over the
        // empty action slot by the widget itself: moving the pointer across
        // the list sends no messages (no view rebuilds).
        col = col.push(if marked {
            row_btn.into()
        } else {
            hover(row_btn, container(result_actions(r)).width(FILL).height(FILL).align_x(Horizontal::Right).align_y(Vertical::Center).padding(Padding { right: 12.0, ..Padding::ZERO }))
        });
    }
    // floating rail: columns stay under their headers with or without overflow
    let rows = scrollable(container(col).padding(Padding { top: 4.0, right: 6.0, bottom: 6.0, left: 6.0 }))
        .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(6).scroller_width(6)))
        .style(theme::scroll)
        .height(FILL);
    // the viewport ends above the card's rounded bottom edge, so a row cut by
    // scrolling reads as more content, not as clipping
    container(column![header, container(hline()).padding([0, 14]), rows])
        .padding(Padding { bottom: 12.0, ..Padding::ZERO })
        .width(FILL)
        .height(FILL)
        .style(theme::card)
        .into()
}

fn batch_tray(s: &State) -> El<'_> {
    let n = s.marked.len();
    let mut list = Column::new().spacing(7);
    for r in s.marked.iter().take(5) {
        list = list.push(row![fit(one_line(clip(&r.name, 23), 13.0, TEXT2, INTER)), one_line(size(r.size_bytes), 13.0, TEXT3, INTER)].spacing(10));
    }
    if n > 5 {
        list = list.push(t(torust::i18n::trf("and {} more", &[&(n - 5)]), 12.5, TEXT3));
    }
    let free = s.disk.map(|(f, _)| torust::i18n::trf(" · {} free", &[&(size(f))])).unwrap_or_default();
    let label = torust::i18n::trf("Download {n}", &[&n]);
    container(
        column![
            row![
                ts(torust::i18n::tr("Ready to download"), 14.5, TEXT),
                one_line(n.to_string(), 13.5, TEXT3, INTER_MEDIUM),
                hfill(),
                button(one_line(torust::i18n::tr("Clear"), 13.0, TEXT2, INTER_MEDIUM)).padding([2, 6]).style(theme::link_btn).on_press(Message::ClearMarks),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            list,
            hline(),
            row![t("Total", 13.0, TEXT2), hfill(), ts(size(s.marked_total()), 13.5, TEXT)],
            button(
                container(row![icon_w(Icon::Down, 16.0, ON_ACCENT, 2.2), one_line(label, 14.0, ON_ACCENT, INTER_SEMIBOLD)].spacing(8).align_y(Alignment::Center))
                    .center_x(FILL)
            )
            .padding([11, 16])
            .width(FILL)
            .style(theme::primary)
            .on_press(Message::DownloadMarked),
            container(
                row![icon(Icon::Folder, 13.0, TEXT3), one_line(torust::i18n::trf("to {}{free}", &[&(clip(&short_dir(&s.prefs.download_dir.to_string_lossy()), 22)), &free]), 12.5, TEXT3, INTER)]
                    .spacing(6)
                    .align_y(Alignment::Center)
            )
            .center_x(FILL),
        ]
        .spacing(12),
    )
    .padding(18)
    .style(theme::batch_tray)
    .into()
}

// ---- seeding & history -----------------------------------------------------------------------

fn seeding_view(s: &State) -> El<'_> {
    let uploaded: u64 = s.seeds.iter().map(|x| x.uploaded).sum();
    let mut spans = vec![sp(format!("{} seeding", s.seeding_count()), TEXT2, INTER)];
    spans.extend(rate_spans(None, Some(s.total_up())));
    spans.push(sp(torust::i18n::trf("  ·  {} uploaded in total", &[&(size(uploaded))]), TEXT2, INTER));
    let sub: El<'_> = rich_text(spans).size(14).into();
    let list: El<'_> = if s.seeds.is_empty() {
        empty_state(Icon::Up, torust::i18n::tr("Nothing seeding yet"), torust::i18n::tr("Finished downloads land here and give back to the swarm."), None)
    } else {
        let rows = s.seeds.iter().map(|sd| (seed_card(s, sd), false)).collect();
        vscroll(container(list_box(rows, 44.0)).padding(Padding { bottom: 24.0, ..Padding::ZERO })).height(FILL).into()
    };
    column![header(torust::i18n::tr("Seeding"), sub, None), list]
        .spacing(22)
        .padding(Padding { top: 26.0, right: 20.0, bottom: 0.0, left: 24.0 })
        .into()
}

/// A search result's copy / download buttons (the row's 66 px action slot).
fn result_actions(r: &TorrentResult) -> El<'_> {
    container(
        row![
            icon_button_sized(Icon::Copy, Message::CopyMagnet(r.magnet.clone()), false, 30.0),
            icon_button_sized(Icon::Down, Message::DownloadResult(r.info_hash.clone()), true, 30.0)
        ]
        .spacing(6),
    )
    .width(66)
    .align_x(Horizontal::Right)
    .into()
}

/// A plain row in a list container that lifts one step under the pointer.
fn hover_row<'a>(id: &str, hovered: bool, content: El<'a>, pad: [u16; 2]) -> El<'a> {
    let c = container(content).padding(pad).width(FILL).style(move |t: &iced::Theme| {
        if hovered {
            theme::raised_box(R_MD)(t)
        } else {
            container::Style::default()
        }
    });
    mouse_area(c).on_enter(Message::Hover(id.to_string())).on_exit(Message::Unhover(id.to_string())).into()
}

fn seed_card<'a>(s: &'a State, sd: &'a SeedItem) -> El<'a> {
    let ratio = if sd.size_bytes > 0 { sd.uploaded as f64 / sd.size_bytes as f64 } else { 0.0 };
    let mut meta = vec![size(sd.size_bytes), format!("{} uploaded", size(sd.uploaded)), format!("ratio {ratio:.2}")];
    if sd.status == SeedStatus::Seeding {
        meta.push(format!("{} peers", sd.peers));
    }
    if let Some(src) = &sd.source {
        meta.push(s.source_label(src));
    }
    let toggle = || match sd.status {
        SeedStatus::Seeding => icon_button(Icon::Pause, Message::ToggleSeed(sd.id.clone()), false),
        _ => icon_button(Icon::Play, Message::ToggleSeed(sd.id.clone()), false),
    };
    // a paused or broken seed keeps its fix (Resume) in view without hover
    let stopped = |label: &'static str, c: Color, mark: Mark| -> El<'a> { row![state_word(label, c, mark), toggle()].spacing(10).align_y(Alignment::Center).into() };
    let right: El<'a> = match sd.status {
        SeedStatus::Seeding => speed_block(sd.upload_speed, String::new(), true),
        SeedStatus::Paused => stopped(torust::i18n::tr("Paused"), TEXT2, Mark::Icon(Icon::Pause)),
        SeedStatus::Missing => stopped(torust::i18n::tr("Files missing"), RED_TEXT, Mark::Dot),
    };
    let hovered = s.hovered.as_deref() == Some(&sd.id);
    let acts = vec![
        toggle(),
        with_tip(icon_button(Icon::Hdd, Message::Recheck(sd.id.clone()), false), torust::i18n::tr("Recheck files")),
        icon_button(Icon::Folder, Message::OpenFolder(sd.dir.clone()), false),
        icon_button(Icon::Copy, Message::CopyMagnet(sd.magnet.clone()), false),
        icon_button(Icon::Trash, Message::AskRemove(sd.id.clone()), false),
    ];
    let content = row![
        container(icon_w(Icon::Magnet, 16.0, TEXT3, 1.9)).padding(Padding { top: 2.0, ..Padding::ZERO }),
        column![ell(sd.name.clone(), 15.0, TEXT, INTER_MEDIUM), meta_line(None, meta, TEXT3)].spacing(4).width(FILL),
        trailing(hovered, right, acts, TRAIL_SEED),
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    hover_row(&sd.id, hovered, content.into(), [14, 16])
}

fn history_row<'a>(s: &'a State, h: &'a HistoryItem, full: bool) -> El<'a> {
    let seeding = s.seeds.iter().any(|x| x.id == h.id && x.status == SeedStatus::Seeding);
    let mut r = row![
        container(icon_w(Icon::Check, 16.0, GREEN, 2.2)).width(16),
        container(ell(h.name.clone(), 14.0, TEXT, INTER)).width(FILL),
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    if let Some(src) = h.source.as_deref().filter(|_| full) {
        r = r.push(container(one_line(clip(&s.source_label(src), 14), 13.0, TEXT3, INTER)).width(90));
    }
    r = r.push(container(one_line(size(h.size_bytes), 13.0, TEXT2, INTER)).width(72).align_x(Horizontal::Right));
    let when: El<'a> = one_line(ago_ms(h.completed_at), 13.0, TEXT3, INTER).into();
    if !full {
        return container(r.push(container(when).width(96).align_x(Horizontal::Right))).padding([12, 16]).into();
    }
    let hovered = s.hovered.as_deref() == Some(&h.id);
    let mut acts: Vec<El<'a>> = Vec::new();
    if !seeding {
        acts.push(icon_button(Icon::Up, Message::StartSeed(h.id.clone()), false));
    }
    acts.push(icon_button(Icon::Folder, Message::OpenFolder(h.dir.clone()), false));
    acts.push(icon_button(Icon::Copy, Message::CopyMagnet(h.magnet.clone()), false));
    acts.push(icon_button(Icon::X, Message::RemoveHistory(h.id.clone()), false));
    // the time gives way to the actions under the pointer (one width for both)
    hover_row(&h.id, hovered, r.push(trailing(hovered, when, acts, TRAIL_WIDE)).into(), [8, 16])
}

fn history_view(s: &State) -> El<'_> {
    let total: u64 = s.history.iter().map(|h| h.size_bytes).sum();
    let sub: El<'_> = t(format!("{} finished downloads · {}", s.history.len(), size(total)), 14.0, TEXT2).into();
    let action: Option<El<'_>> =
        (!s.history.is_empty()).then(|| pill(Some(Icon::Trash), torust::i18n::tr("Clear history"), Some(Message::AskClearHistory), theme::tonal, TEXT).into());
    let body: El<'_> = if s.history.is_empty() {
        empty_state(Icon::History, torust::i18n::tr("No history yet"), torust::i18n::tr("Finished downloads are listed here, newest first."), None)
    } else {
        let rows = s.history.iter().map(|h| (history_row(s, h, true), false)).collect();
        vscroll(container(list_box(rows, 44.0)).padding(Padding { bottom: 24.0, ..Padding::ZERO })).height(FILL).into()
    };
    column![header(torust::i18n::tr("History"), sub, action), body]
        .spacing(22)
        .padding(Padding { top: 26.0, right: 20.0, bottom: 0.0, left: 24.0 })
        .into()
}

// ---- settings ---------------------------------------------------------------------------------

/// Open at login, the tray / menu bar icon, notifications, keeping awake.
/// A choice this desktop can't honour is dimmed and says why.
fn system_settings(s: &State) -> El<'_> {
    use crate::prefs::Desktop;
    use crate::shell::tray_name;
    let d = s.form.desktop;
    let flip = |g: fn(&mut Desktop)| {
        let mut x = d;
        g(&mut x);
        Message::FormDesktop(x)
    };
    // a checkbox with a note under it; `msg` None = not available here
    let opt = |on: bool, label: String, note: Option<String>, msg: Option<Message>, indent: bool| -> El<'static> {
        let live = msg.is_some();
        let line = row![check_box(on && live), t(label, 13.5, if live { TEXT } else { TEXT3 })].spacing(10).align_y(Alignment::Center);
        let mut b = button(line).padding([6, 4]).style(theme::link_btn);
        if let Some(m) = msg {
            b = b.on_press(m);
        }
        let mut c = column![b].spacing(2);
        if let Some(n) = note {
            c = c.push(container(t(n, 12.5, TEXT3)).padding(Padding { left: 32.0, ..Padding::ZERO }));
        }
        container(c).padding(Padding { left: if indent { 28.0 } else { 0.0 }, ..Padding::ZERO }).into()
    };
    let no_tray = s.tray_host == Some(false);
    let tray_label = if cfg!(target_os = "macos") { torust::i18n::tr("Show torust in the menu bar").to_string() } else { torust::i18n::tr("Show torust in the system tray").to_string() };
    let tray_note = no_tray.then(|| torust::i18n::tr("This desktop has no tray. On GNOME, the AppIndicator extension adds one.").to_string());
    let hide_ok = d.tray && !no_tray && s.can_hide;
    let why_not_hide = || {
        if !s.can_hide {
            Some(torust::i18n::tr("Wayland can't hide a window, so this is off here.").to_string())
        } else if !d.tray || no_tray {
            Some(torust::i18n::trf("Needs the {TRAY_NAME} icon.", &[&tray_name()]))
        } else {
            None
        }
    };
    let lang_chip = |label: &'static str, value: Option<torust::i18n::Lang>| {
        let on = s.form.language == value;
        button(one_line(label, 13.0, if on { TEXT } else { TEXT3 }, INTER_MEDIUM))
            .padding([6, 12])
            .style(theme::chip_btn(on))
            .on_press(Message::FormLanguage(value))
    };
    let language = column![
        tm(torust::i18n::tr("Language"), 13.5, TEXT),
        row![
            lang_chip(torust::i18n::tr("Automatic (system)"), None),
            lang_chip(torust::i18n::Lang::En.label(), Some(torust::i18n::Lang::En)),
            lang_chip(torust::i18n::Lang::PtBr.label(), Some(torust::i18n::Lang::PtBr)),
        ]
        .spacing(6),
        t(torust::i18n::tr("Shared with the torust terminal app."), 12.5, TEXT3),
    ]
    .spacing(8);
    let mut c = column![language, opt(
        d.open_at_login,
        torust::i18n::tr("Open torust when you log in").into(),
        None,
        Some(flip(|x| x.open_at_login = !x.open_at_login)),
        false
    )]
    .spacing(6);
    if d.open_at_login {
        c = c.push(opt(
            d.start_minimized,
            torust::i18n::trf("Start in the {TRAY_NAME}, without a window", &[&tray_name()]),
            why_not_hide(),
            hide_ok.then(|| flip(|x| x.start_minimized = !x.start_minimized)),
            true,
        ));
    }
    c = c
        .push(opt(d.tray, tray_label, tray_note, (!no_tray).then(|| flip(|x| x.tray = !x.tray)), false))
        .push(opt(
            d.close_to_tray,
            torust::i18n::trf("Closing the window keeps torust running in the {TRAY_NAME}", &[&tray_name()]),
            why_not_hide().or_else(|| Some(torust::i18n::trf("Downloads go on. Quit from the {TRAY_NAME} icon.", &[&tray_name()]))),
            hide_ok.then(|| flip(|x| x.close_to_tray = !x.close_to_tray)),
            false,
        ))
        .push(opt(
            d.notify,
            torust::i18n::tr("Notify when a download finishes or fails").into(),
            Some(
                if d.notify_in_front {
                    torust::i18n::tr("Finished ones have Open and Show in folder buttons.")
                } else {
                    torust::i18n::tr("While torust is in the background. Finished ones have Open and Show in folder buttons.")
                }
                .into(),
            ),
            Some(flip(|x| x.notify = !x.notify)),
            false,
        ));
    if d.notify {
        c = c
            .push(opt(
                d.notify_small,
                torust::i18n::tr("Also for direct downloads under 10 MB").into(),
                None,
                Some(flip(|x| x.notify_small = !x.notify_small)),
                true,
            ))
            .push(opt(
                d.notify_in_front,
                torust::i18n::tr("Even while torust is in front").into(),
                None,
                Some(flip(|x| x.notify_in_front = !x.notify_in_front)),
                true,
            ))
            .push(opt(d.notify_sound, torust::i18n::tr("With sound").into(), None, Some(flip(|x| x.notify_sound = !x.notify_sound)), true));
    }
    c.push(opt(
        d.keep_awake,
        torust::i18n::tr("Keep the computer awake while downloading").into(),
        Some(torust::i18n::tr("The display can still sleep. Seeding alone doesn't keep it awake.").into()),
        Some(flip(|x| x.keep_awake = !x.keep_awake)),
        false,
    ))
    .push(opt(
        d.motion,
        torust::i18n::tr("Motion effects").into(),
        Some(torust::i18n::tr("Glints on moving bars, rolling numbers, loading shimmers. Off: everything still updates, without motion.").into()),
        Some(flip(|x| x.motion = !x.motion)),
        false,
    ))
    .into()
}

/// Settings and Integration cards fill the main column up to this width (the
/// whole column at the smallest window; capped only on wide ones).
const PAGE_MAX: f32 = 880.0;
/// The page's horizontal padding, and the vertical scrollbar's width plus gap.
const PAGE_PAD: f32 = 24.0;
const RAIL_W: f32 = 14.0;

/// A titled card on the Settings and Integration pages.
fn section<'a>(title: &'static str, side: Option<El<'a>>, body: El<'a>) -> El<'a> {
    let mut head = Row::new().spacing(10).align_y(Alignment::Center).push(ts(title, 16.0, TEXT)).push(hfill());
    if let Some(sd) = side {
        head = head.push(sd);
    }
    container(column![head, body].spacing(18)).padding(24).width(FILL).style(theme::card).into()
}

fn settings_view(s: &State) -> El<'_> {
    fn field<'a>(label: &'static str, hint: &'static str, input: El<'a>) -> El<'a> {
        column![tm(label, 13.5, TEXT), input, t(hint, 12.5, TEXT3)].spacing(8).into()
    }
    let inp = |ph: &'static str, v: &str, f: fn(String) -> Message| -> El<'static> {
        text_input(ph, v).on_input(f).on_submit(Message::SaveSettings).padding([11, 16]).size(14).font(INTER).style(theme::input).into()
    };
    let f = &s.form;
    let downloads = column![
        field(
            torust::i18n::tr("Download folder"),
            torust::i18n::tr("New downloads are saved here. Shared with the torust terminal app."),
            row![
                inp("~/Downloads/torust", &f.download_dir, Message::FormDir),
                pill(Some(Icon::Folder), torust::i18n::tr("Browse…"), Some(Message::PickDir), theme::tonal, TEXT)
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into()
        ),
        field(
            torust::i18n::tr("Max active downloads"),
            torust::i18n::tr("0 = unlimited. Extra downloads wait in the queue. Applies after a restart."),
            container(inp("3", &f.max_downloads, Message::FormMax)).width(140).into()
        ),
    ]
    .spacing(20);
    let seeding = column![
        field(
            torust::i18n::tr("Seed time for new downloads"),
            torust::i18n::tr("Empty = seed until you stop it. Examples: 30m, 2h, 1d."),
            container(inp(torust::i18n::tr("Forever"), &f.seed_time, Message::FormSeedTime)).width(220).into(),
        ),
        field(
            torust::i18n::tr("Stop at share ratio"),
            torust::i18n::tr("Stop seeding once a torrent has uploaded this many times its size (counted since it last started). Empty = no limit. Files stay."),
            container(inp(torust::i18n::tr("No limit"), &f.seed_ratio, Message::FormSeedRatio)).width(220).into(),
        ),
    ]
    .spacing(20);
    // a labelled checkbox row
    let check = |on: bool, label: &'static str, msg: Message| -> El<'static> {
        button(row![check_box(on), t(label, 13.5, TEXT)].spacing(10).align_y(Alignment::Center))
            .padding([6, 4])
            .style(theme::link_btn)
            .on_press(msg)
            .into()
    };
    let pair = |a: El<'static>, b: El<'static>| -> El<'static> { row![container(a).width(FILL), container(b).width(FILL)].spacing(16).into() };
    let speed = {
        let mut c = column![
            pair(
                field(torust::i18n::tr("Download limit"), torust::i18n::tr("Torrents, per second, e.g. 500KB or 5MB. Empty = unlimited."), inp(torust::i18n::tr("Unlimited"), &f.down_limit, Message::FormDownLimit)),
                field(torust::i18n::tr("Upload limit"), torust::i18n::tr("Torrents, per second, e.g. 500KB or 5MB. Empty = unlimited."), inp(torust::i18n::tr("Unlimited"), &f.up_limit, Message::FormUpLimit)),
            ),
            pair(
                field(torust::i18n::tr("Alternative download limit"), torust::i18n::tr("While on, direct downloads get the same cap, separately from torrents."), inp(torust::i18n::tr("Unlimited"), &f.alt_down, Message::FormAltDown)),
                field(torust::i18n::tr("Alternative upload limit"), torust::i18n::tr("Alt speed in the status bar turns these on."), inp(torust::i18n::tr("Unlimited"), &f.alt_up, Message::FormAltUp)),
            ),
            check(f.sched_on, torust::i18n::tr("Switch to the alternative limits on a schedule"), Message::FormSchedOn(!f.sched_on)),
        ]
        .spacing(20);
        if f.sched_on {
            const DAYS: [&str; 7] = ["Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
            let mut days = Row::new().spacing(6);
            for (i, d) in DAYS.iter().enumerate() {
                let bit = 1u8 << i;
                let on = f.sched_days & bit != 0;
                days = days.push(
                    button(one_line(torust::i18n::tr(d), 13.0, if on { TEXT } else { TEXT3 }, INTER_MEDIUM))
                        .padding([6, 10])
                        .style(theme::chip_btn(on))
                        .on_press(Message::FormSchedDay(bit)),
                );
            }
            let time = |v: &str, msg: fn(String) -> Message| -> El<'static> { container(inp("08:00", v, msg)).width(96).into() };
            c = c.push(
                column![
                    days,
                    row![
                        t(torust::i18n::tr("From"), 13.5, TEXT2),
                        time(&f.sched_from, Message::FormSchedFrom),
                        t("to", 13.5, TEXT2),
                        time(&f.sched_to, Message::FormSchedTo),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center),
                    t(torust::i18n::tr("Local time, 24-hour. A range past midnight (22:00 to 07:00) starts on the days picked. Alt speed still works by hand until the next switch."), 12.5, TEXT3),
                ]
                .spacing(12),
            );
        }
        c
    };
    let port_now: El<'_> = match (&s.engine, s.net.listen_port) {
        (EngineState::Ready, Some(p)) => t(torust::i18n::trf("Listening on port {p}", &[&p]), 13.0, TEXT3).into(),
        _ => space().into(),
    };
    let network = column![
        field(
            torust::i18n::tr("VPN interface"),
            torust::i18n::tr("Bind every connection to this interface (e.g. wg0, utun4, tun0). Torrents pause if it goes down. Empty = any."),
            container(inp(torust::i18n::tr("Any interface"), &f.vpn_interface, Message::FormIface)).width(260).into()
        ),
        row![t(torust::i18n::tr("Now:"), 13.0, TEXT3), vpn_badge(s)].spacing(10).align_y(Alignment::Center),
        field(
            torust::i18n::tr("Listening port"),
            torust::i18n::tr("Incoming peer connections. Empty = automatic: a random port, kept for this install. torust can't tell whether the port is reachable from outside."),
            row![container(inp(torust::i18n::tr("Automatic"), &f.peer_port, Message::FormPeerPort)).width(140), port_now].spacing(14).align_y(Alignment::Center).into()
        ),
        check(f.upnp, torust::i18n::tr("Forward the port on the router with UPnP (not while bound to a VPN interface)"), Message::FormUpnp(!f.upnp)),
    ]
    .spacing(14);
    let system = system_settings(s);
    let finish = field(
        torust::i18n::tr("Then"),
        if cfg!(target_os = "macos") {
            torust::i18n::tr("Quit, Sleep and Shut down wait 30 seconds first, so you can cancel. For Shut down, macOS asks once to let torust control System Events.")
        } else {
            torust::i18n::tr("Quit, Sleep and Shut down wait 30 seconds first, so you can cancel.")
        },
        segmented_on(
            FinishAction::ALL.iter().map(|a| (*a, a.label().to_string(), None, f.on_finish == *a)).collect(),
            Message::FormOnFinish,
            false,
            BG,
        ),
    );
    let trackers = field(
        torust::i18n::tr("Extra trackers"),
        torust::i18n::tr("Added to every public torrent. Separate with spaces or commas (udp, http, https, wss)."),
        inp("udp://tracker.example.org:1337/announce", &f.trackers, Message::FormTrackers),
    );
    let privacy: El<'_> = t(torust::i18n::tr("No telemetry, no ads, no accounts. torust only talks to the search sources you use and to torrent peers."), 13.5, TEXT2).into();

    let mut col = column![
        header(torust::i18n::tr("Settings"), t(torust::i18n::tr("Saved to torust's config folder"), 14.0, TEXT2).into(), None),
        section("Downloads", None, downloads.into()),
        section(torust::i18n::tr("System"), None, system),
        section(torust::i18n::tr("Speed"), None, speed.into()),
        section(torust::i18n::tr("Seeding"), None, seeding.into()),
        section(torust::i18n::tr("Direct downloads"), None, integration::http_settings(s, field)),
        section(torust::i18n::tr("Network"), None, network.into()),
        section(torust::i18n::tr("When all downloads finish"), None, finish),
        section("Trackers", None, trackers),
        section(torust::i18n::tr("Privacy"), None, privacy),
    ]
    .spacing(16)
    .max_width(PAGE_MAX);
    col = col.push(gap(4.0));
    // The save bar stays in view (a change far down the page is never lost
    // below the fold); it says when something is unsaved.
    let dirty = s.settings_dirty();
    let note: El<'_> = match &s.form_error {
        Some(e) => row![icon_w(Icon::Alert, 15.0, RED_TEXT, 2.0), container(t(e, 13.5, RED_TEXT)).width(FILL)]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(FILL)
            .into(),
        None if dirty => row![container(space()).width(6).height(6).style(theme::dot(TEXT)), t(torust::i18n::tr("Unsaved changes"), 13.5, TEXT)]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(FILL)
            .into(),
        None => container(t(torust::i18n::tr("All changes saved. A new download folder applies as soon as you pick it."), 13.0, TEXT3)).width(FILL).into(),
    };
    // the bar and its divider span the cards' width (the page scrolls with a
    // rail on the right, so the bar keeps that much clear as well)
    let save_bar = container(
        column![
            hline(),
            row![note, pill(Some(Icon::Check), torust::i18n::tr("Save settings"), dirty.then_some(Message::SaveSettings), theme::primary, ON_ACCENT)]
                .spacing(12)
                .align_y(Alignment::Center),
        ]
        .spacing(12)
        .max_width(PAGE_MAX),
    )
    .padding(Padding { top: 0.0, right: PAGE_PAD + RAIL_W, bottom: 12.0, left: PAGE_PAD })
    .width(FILL)
    .style(theme::save_bar);
    column![
        vscroll(container(col).padding(Padding { top: 26.0, right: PAGE_PAD, bottom: 20.0, left: PAGE_PAD })).height(FILL),
        save_bar,
    ]
    .height(FILL)
    .into()
}
