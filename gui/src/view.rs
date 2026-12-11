//! Rendering only: `view(&State)` builds the widget tree. No state changes here.
use crate::graph::{Dashed, SpeedGraph};
use crate::icons::{icon, icon_w, logo, Icon};
use crate::state::*;
use crate::theme::{self, Fill as BarFill, *};
use iced::alignment::{Horizontal, Vertical};
use iced::widget::text::{Span, Wrapping};
use iced::widget::{
    button, canvas, center, column, container, mouse_area, opaque, progress_bar, responsive, rich_text, row, scrollable, space,
    span, stack, text, text_input, Column, Row,
};
use iced::{Alignment, Color, Element, Font, Length, Padding};
use torust::types::*;
use torust::util::format::{format_bytes_per_sec, format_eta_short, format_relative};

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
/// (~0.52 em) from the width `responsive` hands us and clips to that.
fn ell<'a>(s: String, size: f32, color: Color, font: Font) -> El<'a> {
    container(responsive(move |avail| {
        let max = ((avail.width / (size * 0.52)).floor() as usize).max(4);
        El::from(one_line(clip(&s, max), size, color, font))
    }))
    .width(FILL)
    .height((size * 1.35).ceil())
    .clip(true)
    .into()
}

/// Rough width of one line of Inter (digits and capitals run wider than
/// `ell`'s average, so this leans high: better to fall back early than clip).
fn est_w(s: &str, size: f32) -> f32 {
    s.chars().count() as f32 * size * 0.58
}

/// A row that needs about `need` px: shown whole when it fits, otherwise
/// `narrow` (usually one `ell` line) so nothing is cut mid-word.
fn adapt<'a>(need: f32, h: f32, full: impl Fn() -> El<'a> + 'a, narrow: impl Fn() -> El<'a> + 'a) -> El<'a> {
    container(responsive(move |avail| if avail.width >= need { full() } else { narrow() }))
        .width(FILL)
        .height(h)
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
    r.trim_end_matches(" ago").split(' ').next().unwrap_or("").replace("hr", "h")
}

fn ago_ms(ms: i64) -> String {
    let r = format_relative(Some(ms / 1000));
    if r == "now" {
        "just now".into()
    } else {
        r.replace("hr", " hr").replace("m ago", " min ago").replace("  ", " ")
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

fn kind_icon(name: &str) -> Icon {
    let l = name.to_ascii_lowercase();
    if [".iso", ".img", ".dmg", "linux", "ubuntu", "debian", "fedora", "arch"].iter().any(|e| l.contains(e)) {
        Icon::Disc
    } else if [".mkv", ".mp4", ".avi", "1080p", "2160p", "720p", "bluray", "web-dl", "(19", "(20"].iter().any(|e| l.contains(e)) {
        Icon::Film
    } else if l.contains("repack") || l.contains("fitgirl") {
        Icon::Game
    } else {
        Icon::Archive
    }
}

fn chip<'a>(label: impl Into<String>, fg: Color, ic: Option<Icon>) -> El<'a> {
    let mut r = Row::new().spacing(5).align_y(Alignment::Center);
    if let Some(i) = ic {
        r = r.push(icon_w(i, 12.0, fg, 2.2));
    }
    r = r.push(one_line(label.into(), 11.5, fg, INTER_SEMIBOLD));
    container(r).padding([3, 10]).style(theme::chip(fg)).into()
}

fn icon_button<'a>(i: Icon, msg: Message, accent: bool) -> El<'a> {
    icon_button_sized(i, msg, accent, 34.0)
}

fn icon_button_sized<'a>(i: Icon, msg: Message, accent: bool, side: f32) -> El<'a> {
    button(center(icon(i, 16.0, Color::WHITE).style(move |_, s| iced::widget::svg::Style {
        color: Some(if matches!(s, iced::widget::svg::Status::Hovered) && !accent { TEXT } else if accent && matches!(s, iced::widget::svg::Status::Hovered) { Color::WHITE } else { TEXT2 }),
    })))
    .width(side)
    .height(side)
    .padding(0)
    .style(icon_btn(accent))
    .on_press(msg)
    .into()
}

fn pill<'a>(
    ic: Option<Icon>,
    label: &'a str,
    msg: Option<Message>,
    style: fn(&iced::Theme, button::Status) -> button::Style,
    fg: Color,
) -> button::Button<'a, Message> {
    let mut r = Row::new().spacing(8).align_y(Alignment::Center);
    if let Some(i) = ic {
        r = r.push(icon_w(i, 16.0, fg, 2.0));
    }
    r = r.push(one_line(label, 13.5, fg, INTER_SEMIBOLD));
    button(r).padding([9, 18]).style(style).on_press_maybe(msg)
}

fn kbd<'a>(k: &'a str) -> El<'a> {
    container(one_line(k, 11.0, TEXT2, INTER_MEDIUM)).padding([2, 7]).style(theme::kbd).into()
}

fn hline<'a>() -> El<'a> {
    container(space()).width(FILL).height(1).style(theme::hairline).into()
}

fn health(peers: u32) -> (Color, usize) {
    match peers {
        0 => (RED, 0),
        1..=4 => (TAN, 1),
        5..=19 => (TEXT2, 2),
        _ => (GOLD, 3),
    }
}

fn health_bars<'a>(peers: u32) -> El<'a> {
    let (c, n) = health(peers);
    let mut r = Row::new().spacing(2).align_y(Alignment::End);
    for i in 0..3 {
        let on = i < n.max(if peers == 0 { 0 } else { 1 });
        r = r.push(container(space()).width(4).height((5 + i * 2) as f32).style(theme::dot(if on { c } else { TRACK })));
    }
    r.into()
}

fn bar<'a>(v: f32, fill: BarFill, girth: f32) -> El<'a> {
    progress_bar(0.0..=1.0, v.clamp(0.0, 1.0)).girth(girth).style(theme::bar(fill)).into()
}

fn header<'a>(title: &'a str, sub: El<'a>, action: Option<El<'a>>) -> El<'a> {
    // The text takes what the action leaves (it wraps, the action never shrinks).
    let mut r = Row::new().spacing(16).push(column![ts(title, 22.0, TEXT), sub].spacing(6).width(FILL)).align_y(Alignment::End);
    if let Some(a) = action {
        r = r.push(a);
    }
    r.into()
}

fn fab<'a>() -> El<'a> {
    button(
        row![icon_w(Icon::Plus, 16.0, Color::WHITE, 2.6), one_line("Add download", 14.0, Color::WHITE, INTER_SEMIBOLD)]
            .spacing(8)
            .align_y(Alignment::Center),
    )
    .padding([10, 20])
    .style(theme::fab)
    .on_press(Message::OpenAdd)
    .into()
}

fn segmented_sized<'a, T: Copy + 'a>(items: Vec<(T, String, Option<usize>, bool)>, msg: impl Fn(T) -> Message + 'a, compact: bool) -> El<'a> {
    let (pad, fs) = if compact { ([6, 10], 12.5) } else { ([7, 14], 13.0) };
    let mut r = Row::new().spacing(2);
    for (v, label, count, on) in items {
        let mut inner = Row::new().spacing(5).align_y(Alignment::Center).push(one_line(label, fs, if on { TEXT } else { TEXT2 }, INTER_MEDIUM));
        if let Some(c) = count {
            inner = inner.push(one_line(c.to_string(), 11.5, if on { ORANGE_TEXT } else { TEXT3 }, INTER_SEMIBOLD));
        }
        r = r.push(button(inner).padding(pad).style(theme::segment(on)).on_press(msg(v)));
    }
    container(r).padding(4).style(theme::pill_box).into()
}

fn empty_state<'a>(ic: Icon, title: &'a str, body: &'a str, action: Option<El<'a>>) -> El<'a> {
    let mut c = column![
        container(icon(ic, 30.0, TAN)).padding(18).style(theme::tile(TAN)),
        ts(title, 19.0, TEXT),
        t(body, 13.5, TEXT2).align_x(Horizontal::Center),
    ]
    .spacing(14)
    .align_x(Alignment::Center)
    .max_width(420);
    if let Some(a) = action {
        c = c.push(gap(4.0)).push(a);
    }
    center(c).padding(40).into()
}

// ---- root ----------------------------------------------------------------------------

/// Below this window width the sidebar folds to icons and side panels that
/// are only shortcuts step aside, so lists keep room for names.
pub const COMPACT_BELOW: f32 = 1100.0;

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
    if s.file_hover {
        layers.push(drop_overlay());
    }
    stack(layers).width(FILL).height(FILL).into()
}

fn modal<'a>(dialog: El<'a>, cancel: Message) -> El<'a> {
    stack![
        opaque(mouse_area(container(space()).width(FILL).height(FILL).style(theme::scrim)).on_press(cancel)),
        center(opaque(dialog)),
    ]
    .into()
}

fn drop_overlay<'a>() -> El<'a> {
    let content = column![
        container(icon(Icon::File, 34.0, TAN)).padding(20).style(theme::tile(TAN)),
        ts("Drop to add", 26.0, TEXT),
        t("You choose the files and the folder before a .torrent starts", 14.0, TEXT2),
    ]
    .spacing(16)
    .align_x(Alignment::Center);
    container(stack![
        canvas(Dashed { radius: 28.0, color: TAN }).width(FILL).height(FILL),
        center(content),
    ])
    .padding(24)
    .width(FILL)
    .height(FILL)
    .style(theme::drop_overlay)
    .into()
}

fn toasts(s: &State) -> El<'_> {
    let mut c = Column::new().spacing(10).align_x(Alignment::End);
    for tst in &s.toasts {
        let ic = if tst.error { icon_w(Icon::Alert, 16.0, RED_TEXT, 2.0) } else { icon_w(Icon::Check, 16.0, GOLD, 2.2) };
        c = c.push(
            container(row![ic, t(clip(&tst.text, 80), 13.5, TEXT)].spacing(10).align_y(Alignment::Center))
                .padding([12, 20])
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

fn add_dialog(s: &State) -> El<'_> {
    let input = text_input("Paste a magnet, info hash, .torrent or https:// link", &s.magnet_input)
        .on_input(Message::MagnetInput)
        .on_submit(Message::SubmitMagnet)
        .padding([13, 16])
        .size(14)
        .font(INTER)
        .style(theme::input);
    let can_add = !s.magnet_input.trim().is_empty();
    container(
        column![
            row![
                container(icon(Icon::Magnet, 22.0, ORANGE_TEXT)).padding(12).style(theme::tile(ORANGE)),
                column![ts("Add a download", 22.0, TEXT), t("Torrents go to the torrent engine, other web links download directly", 13.0, TEXT2)].spacing(4),
            ]
            .spacing(14)
            .align_y(Alignment::Center),
            input,
            row![
                pill(Some(Icon::Folder), "Browse .torrent…", Some(Message::BrowseTorrent), theme::tonal, TEXT),
                pill(Some(Icon::Copy), "Paste", Some(Message::PasteShortcut), theme::tonal, TEXT),
                hfill(),
                pill(None, "Cancel", Some(Message::CloseAdd), theme::ghost, TEXT2),
                pill(Some(Icon::Down), "Add", can_add.then_some(Message::SubmitMagnet), theme::primary, Color::WHITE),
            ]
            .spacing(8)
            .align_y(Alignment::Center),
            t(
                format!(
                    "Torrents show their files first, so you can pick what to get and where. Default folder: {}",
                    short_dir(&s.prefs.download_dir.to_string_lossy())
                ),
                12.0,
                TEXT3
            ),
        ]
        .spacing(18),
    )
    .padding(28)
    .width(560)
    .style(theme::modal)
    .into()
}

fn check_box<'a>(on: bool) -> El<'a> {
    check_tri(if on { Tri::On } else { Tri::Off })
}

/// A checkbox that can also show "some" (a dash), for folders.
fn check_tri<'a>(v: Tri) -> El<'a> {
    let on = v != Tri::Off;
    let inner: El<'a> = match v {
        Tri::On => icon_w(Icon::Check, 12.0, Color::WHITE, 2.8).into(),
        Tri::Partial => container(space()).width(8).height(2).style(theme::dot(Color::WHITE)).into(),
        Tri::Off => space().into(),
    };
    container(center(inner)).width(18).height(18).style(move |_| container::Style {
        background: on.then_some(ORANGE.into()),
        border: iced::Border { color: if on { ORANGE } else { color_hex(0x55555c) }, width: 1.5, radius: 6.0.into() },
        ..Default::default()
    })
    .into()
}

fn color_hex(v: u32) -> Color {
    Color::from_rgb8((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

fn confirm_dialog(c: &Confirm) -> El<'_> {
    let (title, body, action): (String, &str, &str) = match c.kind {
        ConfirmKind::Remove => (format!("Remove “{}”?", clip(&c.name, 48)), "It leaves your lists and stops transferring.", "Remove"),
        ConfirmKind::ClearHistory => {
            ("Clear history?".into(), "Finished items are forgotten and stop seeding. Files stay on disk.", "Clear history")
        }
    };
    let mut col = column![
        row![container(icon(Icon::Trash, 20.0, RED_TEXT)).padding(12).style(theme::tile(RED)), ts(title, 20.0, TEXT)]
            .spacing(14)
            .align_y(Alignment::Center),
        t(body, 13.5, TEXT2),
    ]
    .spacing(16);
    if c.kind == ConfirmKind::Remove {
        col = col.push(
            button(
                row![check_box(c.delete_files), t("Also delete the downloaded files", 13.5, TEXT)]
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
            pill(None, "Cancel", Some(Message::ConfirmCancel), theme::ghost, TEXT2),
            pill(Some(Icon::Trash), action, Some(Message::ConfirmOk), theme::danger, Color::WHITE),
        ]
        .spacing(8),
    );
    container(col).padding(28).width(480).style(theme::modal).into()
}

// ---- sidebar & status bar -----------------------------------------------------------------

fn sidebar(s: &State, compact: bool) -> El<'_> {
    let nav = |ic: Icon, label: &'static str, v: View, count: Option<usize>| -> El<'_> {
        let on = s.view == v;
        if compact {
            let i = container(icon_w(ic, 20.0, if on { ORANGE_TEXT } else { TEXT2 }, 2.0)).center_x(FILL);
            return button(i).padding([12, 0]).width(FILL).style(theme::nav(on)).on_press(Message::Nav(v)).into();
        }
        let mut r = Row::new()
            .spacing(12)
            .align_y(Alignment::Center)
            .push(icon_w(ic, 18.0, if on { ORANGE_TEXT } else { TEXT2 }, 2.0))
            .push(one_line(label, 14.0, if on { TEXT } else { TEXT2 }, INTER_MEDIUM))
            .push(hfill());
        if let Some(n) = count.filter(|n| *n > 0) {
            let badge: El<'_> = if on {
                container(one_line(n.to_string(), 11.5, Color::WHITE, INTER_SEMIBOLD)).padding([2, 9]).style(theme::chip(ORANGE)).style(
                    |_| container::Style {
                        background: Some(ORANGE.into()),
                        border: iced::border::rounded(R_PILL),
                        ..Default::default()
                    },
                )
                .into()
            } else {
                one_line(n.to_string(), 12.0, TEXT3, INTER_MEDIUM).into()
            };
            r = r.push(badge);
        }
        button(r).padding([11, 16]).width(FILL).style(theme::nav(on)).on_press(Message::Nav(v)).into()
    };

    let disk: El<'_> = {
        let dir = s.prefs.download_dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "Downloads".into());
        let (free, used) = match s.disk {
            Some((free, total)) if total > 0 => (format!("{} free", size(free)), 1.0 - free as f32 / total as f32),
            _ => ("—".into(), 0.0),
        };
        container(
            column![
                row![icon(Icon::Hdd, 14.0, TEXT2), fit(one_line(dir, 12.0, TEXT2, INTER)), one_line(free, 12.0, TEXT, INTER_MEDIUM)]
                    .spacing(6)
                    .align_y(Alignment::Center),
                bar(used, BarFill::Queued, 6.0),
            ]
            .spacing(10),
        )
        .padding(14)
        .style(theme::card_r(18.0))
        .into()
    };

    if compact {
        return container(
            column![
                container(logo(32.0)).center_x(FILL).padding(Padding { top: 10.0, bottom: 30.0, ..Padding::ZERO }),
                nav(Icon::Search, "Search", View::Search, None),
                nav(Icon::Down, "Downloads", View::Downloads, None),
                nav(Icon::Up, "Seeding", View::Seeding, None),
                nav(Icon::History, "History", View::History, None),
                container(hline()).padding([10, 6]),
                nav(Icon::Plug, "Integration", View::Integration, None),
                nav(Icon::Gear, "Settings", View::Settings, None),
            ]
            .spacing(4),
        )
        .padding(Padding { top: 22.0, right: 10.0, bottom: 14.0, left: 10.0 })
        .width(72)
        .height(FILL)
        .style(theme::sidebar)
        .into();
    }
    container(
        column![
            container(row![logo(28.0), text("torust").size(20).color(TEXT).font(INTER_SEMIBOLD)].spacing(10).align_y(Alignment::Center))
                .padding(Padding { top: 6.0, right: 0.0, bottom: 26.0, left: 14.0 }),
            nav(Icon::Search, "Search", View::Search, None),
            nav(Icon::Down, "Downloads", View::Downloads, Some(s.download_count())),
            nav(Icon::Up, "Seeding", View::Seeding, Some(s.seeding_count())),
            nav(Icon::History, "History", View::History, Some(s.history.len())),
            container(hline()).padding([10, 12]),
            nav(Icon::Plug, "Integration", View::Integration, None),
            nav(Icon::Gear, "Settings", View::Settings, None),
            space::vertical(),
            disk,
        ]
        .spacing(4),
    )
    .padding(Padding { top: 22.0, right: 14.0, bottom: 14.0, left: 14.0 })
    .width(228)
    .height(FILL)
    .style(theme::sidebar)
    .into()
}

fn vpn_badge(s: &State) -> El<'_> {
    match (&s.net.interface, s.net.online) {
        (Some(i), true) => container(
            row![icon_w(Icon::Shield, 13.0, TAN, 2.0), one_line("VPN", 12.0, TAN, INTER_MEDIUM), one_line(i.clone(), 11.5, TEXT, MONO)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([3, 11])
        .style(theme::outline_chip(TAN, alpha(TAN, 0.08)))
        .into(),
        (Some(i), false) => container(
            row![icon_w(Icon::Alert, 13.0, RED_TEXT, 2.0), one_line(format!("VPN {i} down"), 12.0, RED_TEXT, INTER_MEDIUM)]
                .spacing(6)
                .align_y(Alignment::Center),
        )
        .padding([3, 11])
        .style(theme::outline_chip(RED, alpha(RED, 0.10)))
        .into(),
        (None, _) => container(
            row![icon_w(Icon::Shield, 13.0, TEXT3, 2.0), one_line("No VPN bound", 12.0, TEXT3, INTER_MEDIUM)].spacing(6).align_y(Alignment::Center),
        )
        .padding([3, 11])
        .style(theme::outline_chip(TEXT3, Color::TRANSPARENT))
        .into(),
    }
}

fn status_bar(s: &State) -> El<'_> {
    let item = |ic: Icon, c: Color, label: String, font: Font| -> El<'_> {
        row![icon_w(ic, 14.0, c, 2.0), one_line(label, 12.5, c, font)].spacing(6).align_y(Alignment::Center).into()
    };
    let engine: El<'_> = match &s.engine {
        EngineState::Starting => one_line("Starting engine…", 12.0, TEXT3, INTER).into(),
        EngineState::Failed(_) => one_line("Engine offline", 12.0, RED_TEXT, INTER_MEDIUM).into(),
        EngineState::Demo => one_line("Demo data", 12.0, TEXT3, INTER).into(),
        EngineState::Ready => match s.net.listen_port {
            Some(p) => one_line(format!("Port {p}"), 12.0, TEXT3, INTER).into(),
            None => space().into(),
        },
    };
    let free = s.disk.map(|(f, _)| format!("{} free", size(f))).unwrap_or_else(|| "—".into());
    container(
        row![
            item(Icon::Down, ORANGE_TEXT, rate(s.total_down()), INTER_SEMIBOLD),
            item(Icon::Up, TAN, rate(s.total_up()), INTER_SEMIBOLD),
            item(Icon::Peers, TEXT2, format!("{} peers", s.total_peers()), INTER),
            if s.http_active().0 > 0 { item(Icon::Link, TEXT2, format!("{} connections", s.http_active().1), INTER) } else { space().into() },
            item(Icon::Hdd, TEXT2, free, INTER),
            hfill(),
            engine,
            vpn_badge(s),
        ]
        .spacing(22)
        .align_y(Alignment::Center),
    )
    .padding([0, 18])
    .height(36)
    .width(FILL)
    .align_y(Vertical::Center)
    .style(theme::status_bar)
    .into()
}

// ---- downloads ------------------------------------------------------------------------------

fn downloads_view(s: &State, compact: bool) -> El<'_> {
    let downloading = s.count(DlFilter::Active);
    let queued = s.count(DlFilter::Queued);
    let paused = s.count(DlFilter::Paused);
    let failed = s.count(DlFilter::Failed);
    let mut spans: Vec<Span<'_, (), Font>> = Vec::new();
    if s.items.is_empty() && s.http.is_empty() {
        spans.push(sp("Nothing in the queue", TEXT2, INTER));
    } else {
        spans.push(sp(format!("{downloading} downloading"), TEXT2, INTER));
        if downloading > 0 {
            spans.push(sp(" at ", TEXT2, INTER));
            spans.push(sp(rate(s.total_down()), ORANGE_TEXT, INTER_SEMIBOLD));
        }
        for (n, l) in [(queued, "queued"), (paused, "paused"), (failed, "failed")] {
            if n > 0 {
                spans.push(sp(format!("  ·  {n} {l}"), TEXT2, INTER));
            }
        }
    }
    let sub: El<'_> = rich_text(spans).size(13).into();

    let filters = segmented_sized(
        DlFilter::ALL.iter().map(|f| (*f, f.label().to_string(), Some(s.count(*f)), s.filter == *f)).collect(),
        Message::Filter,
        compact,
    );

    let list: El<'_> = if s.items.is_empty() && s.http.is_empty() {
        empty_state(
            Icon::Down,
            "Nothing downloading yet",
            "Search every source at once, paste a magnet or any download link with ⌘V, or drop a .torrent anywhere on this window.",
            Some(pill(Some(Icon::Search), "Search torrents", Some(Message::Nav(View::Search)), theme::tonal, TEXT).into()),
        )
    } else {
        let mut col = Column::new().spacing(10);
        let visible = s.visible_rows();
        if visible.is_empty() {
            col = col.push(container(t("Nothing here with this filter.", 13.5, TEXT2)).padding(24));
        }
        for row in visible {
            col = col.push(match row {
                DlRow::Torrent(it) => download_card(s, it),
                DlRow::Http(h) => http_card(s, h),
            });
        }
        if !s.history.is_empty() {
            col = col.push(gap(10.0));
            col = col.push(
                row![
                    ts("Recently finished", 14.0, TEXT2),
                    one_line(s.history.len().min(3).to_string(), 13.0, TEXT3, INTER_MEDIUM),
                    container(hline()).width(FILL).padding([0, 6]),
                    button(one_line("Show all in History", 12.5, TEXT2, INTER_MEDIUM)).padding([4, 8]).style(theme::link_btn).on_press(Message::Nav(View::History)),
                ]
                .spacing(10)
                .align_y(Alignment::Center),
            );
            let mut done = Column::new();
            for (i, h) in s.history.iter().take(3).enumerate() {
                if i > 0 {
                    done = done.push(hline());
                }
                done = done.push(history_row(s, h, false));
            }
            col = col.push(container(done).style(theme::card).padding([4, 6]));
        }
        vscroll(container(col).padding(Padding { bottom: 24.0, ..Padding::ZERO }))
            .height(FILL)
            .into()
    };

    let center_col = column![
        header("Downloads", sub, Some(fab())),
        if compact { filters } else { row![filters, hfill(), one_line("Newest first", 12.5, TEXT3, INTER)].align_y(Alignment::Center).into() },
        list,
    ]
    .spacing(16)
    .padding(Padding { top: 30.0, right: 14.0, bottom: 0.0, left: 32.0 })
    .width(FILL);

    let right: El<'_> = match (s.selected_item(), s.selected_http()) {
        (Some(it), _) => inspector(s, it),
        (None, Some(h)) => http_inspector(s, h),
        (None, None) if compact => return center_col.into(),
        (None, None) => container(vscroll(column![drop_tile(s), shortcuts_card()].spacing(16)))
            .padding([28, 22])
            .width(344)
            .height(FILL)
            .style(theme::inspector)
            .into(),
    };
    row![center_col, right].into()
}

fn status_fill(st: DownloadStatus) -> BarFill {
    match st {
        DownloadStatus::Downloading => BarFill::Download,
        DownloadStatus::Paused => BarFill::Paused,
        DownloadStatus::Failed => BarFill::Error,
        DownloadStatus::Completed => BarFill::Done,
        DownloadStatus::Queued => BarFill::Queued,
    }
}

fn download_card<'a>(s: &'a State, it: &'a QueueItem) -> El<'a> {
    let selected = s.selected.as_deref() == Some(&it.id);
    let failed = it.status == DownloadStatus::Failed;
    let progress = s.shown_progress(it);
    let pct = (it.progress * 100.0).floor() as u32;
    let tile_i = if failed { Icon::Alert } else { kind_icon(&it.name) };
    let tile = container(center(icon(tile_i, 22.0, if failed { RED_TEXT } else { TAN }))).width(48).height(48);
    // neutral tonal tile, color only in the icon (red tint stays for failures)
    let tile = if failed { tile.style(theme::tile(RED)) } else { tile.style(theme::raised_box(R_TILE)) };

    let source = it.source.as_deref().map(|x| s.source_label(x));
    let dot = || container(space()).width(3).height(3).style(theme::dot(TEXT3));
    let mut meta = Row::new().spacing(8).align_y(Alignment::Center);
    match it.status {
        DownloadStatus::Failed => {
            meta = meta.push(ell(format!("{} · {}% done", it.error.as_deref().unwrap_or("Failed"), pct), 12.5, RED_TEXT, INTER));
        }
        DownloadStatus::Queued => {
            let src = source.as_deref().map(|x| format!("  ·  {x}")).unwrap_or_default();
            meta = meta.push(ell(format!("{}  ·  Starts when a slot frees up{src}", size(it.total_bytes)), 12.5, TEXT2, INTER));
        }
        DownloadStatus::Paused => {
            let src = source.as_deref().map(|x| format!("  ·  {x}")).unwrap_or_default();
            meta = meta.push(ell(format!("{}  ·  Paused{src}", of_size(it.downloaded_bytes, it.total_bytes)), 12.5, TEXT2, INTER));
        }
        _ => {
            let done = if it.total_bytes > 0 { of_size(it.downloaded_bytes, it.total_bytes) } else { "Fetching metadata…".into() };
            let peers = format!("{} peers", it.peers);
            let src = source.filter(|_| it.status == DownloadStatus::Downloading || it.status == DownloadStatus::Completed);
            // text + dot + bars (14) + text [+ dot + source], 8 px between each
            let mut need = est_w(&done, 12.5) + est_w(&peers, 12.5) + 3.0 + 14.0 + 3.0 * 8.0;
            if let Some(x) = &src {
                need += 3.0 + est_w(x, 12.5) + 2.0 * 8.0;
            }
            let compact = [Some(done.clone()), Some(peers.clone()), src.clone()].into_iter().flatten().collect::<Vec<_>>().join("  ·  ");
            meta = meta.push(adapt(
                need,
                18.0,
                move || {
                    let mut r = Row::new()
                        .spacing(8)
                        .align_y(Alignment::Center)
                        .push(one_line(done.clone(), 12.5, TEXT2, INTER))
                        .push(dot())
                        .push(health_bars(it.peers))
                        .push(one_line(peers.clone(), 12.5, TEXT2, INTER));
                    if let Some(x) = &src {
                        r = r.push(dot()).push(one_line(x.clone(), 12.5, TEXT2, INTER));
                    }
                    r.into()
                },
                move || ell(compact.clone(), 12.5, TEXT2, INTER),
            ));
        }
    }
    let meta = fit(meta);

    let right: El<'a> = match it.status {
        DownloadStatus::Downloading => {
            let (n, u) = rate_parts(it.speed);
            let eta = format_eta_short(it.eta);
            column![
                row![
                    icon_w(Icon::Down, 15.0, ORANGE_TEXT, 2.2),
                    one_line(n, 17.0, ORANGE_TEXT, INTER_SEMIBOLD),
                    one_line(u, 11.5, TEXT2, INTER_MEDIUM)
                ]
                .spacing(4)
                .align_y(Alignment::Center),
                one_line(if eta.is_empty() { "—".to_string() } else { format!("{eta} left") }, 12.0, TEXT2, INTER),
            ]
            .spacing(3)
            .align_x(Alignment::End)
            .into()
        }
        DownloadStatus::Queued => chip("Queued", TAN, None),
        DownloadStatus::Paused => chip("Paused", TAN, Some(Icon::Pause)),
        DownloadStatus::Completed => chip("Done", GOLD, Some(Icon::Check)),
        DownloadStatus::Failed => row![
            pill(Some(Icon::Refresh), "Retry", Some(Message::Retry(it.id.clone())), theme::tonal, TEXT),
        ]
        .into(),
    };

    let show_actions = selected || s.hovered.as_deref() == Some(&it.id);
    let mut actions = Row::new().spacing(6);
    match it.status {
        DownloadStatus::Downloading | DownloadStatus::Queued => actions = actions.push(icon_button(Icon::Pause, Message::Pause(it.id.clone()), false)),
        DownloadStatus::Paused => actions = actions.push(icon_button(Icon::Play, Message::Resume(it.id.clone()), false)),
        _ => {}
    }
    actions = actions.push(icon_button(Icon::Trash, Message::AskRemove(it.id.clone()), false));
    // The slot keeps its width (2 x 34 + 6) so rates and chips never shift.
    let actions: El<'a> = container(if show_actions || failed { El::from(actions) } else { El::from(space()) })
        .width(74)
        .align_x(Horizontal::Right)
        .into();

    let top = row![
        tile,
        column![ell(it.name.clone(), 14.0, TEXT, INTER_MEDIUM), meta].spacing(6).width(FILL),
        container(right).width(if failed { Length::Shrink } else { Length::Fixed(112.0) }).align_x(Horizontal::Right),
        actions,
    ]
    .spacing(16)
    .align_y(Alignment::Center);

    let pct_color = match it.status {
        DownloadStatus::Failed => RED_TEXT,
        DownloadStatus::Queued => TEXT3,
        DownloadStatus::Paused => TEXT2,
        _ => TEXT,
    };
    let prog = row![
        bar(progress, status_fill(it.status), 10.0),
        container(one_line(format!("{pct}%"), 13.5, pct_color, INTER_SEMIBOLD)).width(46).align_x(Horizontal::Right),
    ]
    .spacing(12)
    .align_y(Alignment::Center);

    let card = button(column![top, container(prog).padding(Padding { left: 64.0, ..Padding::ZERO })].spacing(12))
        .padding([16, 18])
        .width(FILL)
        .style(theme::card_btn(selected, failed))
        .on_press(Message::Select(it.id.clone()));
    mouse_area(card).on_enter(Message::Hover(it.id.clone())).on_exit(Message::Unhover(it.id.clone())).into()
}

fn status_chip<'a>(st: DownloadStatus) -> El<'a> {
    match st {
        DownloadStatus::Downloading => chip("Downloading", ORANGE_TEXT, Some(Icon::Down)),
        DownloadStatus::Queued => chip("Queued", TAN, None),
        DownloadStatus::Paused => chip("Paused", TAN, Some(Icon::Pause)),
        DownloadStatus::Completed => chip("Completed", GOLD, Some(Icon::Check)),
        DownloadStatus::Failed => chip("Failed", RED_TEXT, Some(Icon::Alert)),
    }
}

fn stat<'a>(k: &'a str, v: El<'a>) -> El<'a> {
    container(column![t(k, 11.5, TEXT2), v].spacing(5)).padding([12, 14]).width(FILL).style(theme::raised_box(16.0)).into()
}

fn kv<'a>(k: &'a str, v: El<'a>) -> El<'a> {
    row![t(k, 12.5, TEXT2), hfill(), v].align_y(Alignment::Center).padding([9, 0]).into()
}

fn inspector<'a>(s: &'a State, it: &'a QueueItem) -> El<'a> {
    let pct = (it.progress * 100.0).floor() as u32;
    let eta = format_eta_short(it.eta);
    let mut of = of_size(it.downloaded_bytes, it.total_bytes);
    if it.status == DownloadStatus::Downloading && !eta.is_empty() {
        of = format!("{of} · {eta} left");
    }
    let trackers = torust::sources::magnet::parse_input(&it.magnet).map(|m| m.trackers).unwrap_or_default();
    let tabs = segmented_sized(
        vec![
            (InspTab::Files, "Files".to_string(), it.files.map(|n| n as usize), s.tab == InspTab::Files),
            (InspTab::Peers, "Peers".to_string(), Some(it.peers as usize), s.tab == InspTab::Peers),
            (InspTab::Trackers, "Trackers".to_string(), Some(trackers.len()), s.tab == InspTab::Trackers),
            (InspTab::Speed, "Speed".to_string(), None, s.tab == InspTab::Speed),
        ],
        Message::Tab,
        true,
    );

    let samples = s.graph(&it.id);
    let tab_body: El<'a> = match s.tab {
        InspTab::Speed => {
            let g = SpeedGraph { samples: samples.clone(), span: s.range.samples() };
            let max = g.max();
            let ranges = segmented_sized(
                [GraphRange::M1, GraphRange::M10, GraphRange::H1].iter().map(|r| (*r, r.label().to_string(), None, s.range == *r)).collect(),
                Message::Range,
                true,
            );
            let avg = if samples.is_empty() { 0.0 } else { samples.iter().sum::<f32>() / samples.len() as f32 };
            let range_label = match s.range {
                GraphRange::M1 => "1 min ago",
                GraphRange::M10 => "10 min ago",
                GraphRange::H1 => "1 hr ago",
            };
            column![
                container(
                    column![
                        row![
                            container(space()).width(12).height(3).style(theme::dot(ORANGE_TEXT)),
                            t("Down", 12.0, TEXT2),
                            hfill(),
                            ranges
                        ]
                        .spacing(6)
                        .align_y(Alignment::Center),
                        canvas(g).width(FILL).height(104),
                        row![t(range_label, 11.5, TEXT3), hfill(), t(format!("{} max", rate(max as u64)), 11.5, TEXT3), hfill(), t("now", 11.5, TEXT3)],
                    ]
                    .spacing(10)
                )
                .padding(14)
                .style(theme::card_r(20.0)),
                column![
                    kv("Average down", t(rate(avg as u64), 12.5, TEXT).into()),
                    hline(),
                    kv("Peak down", t(rate(max as u64), 12.5, TEXT).into()),
                ],
            ]
            .spacing(12)
            .into()
        }
        InspTab::Files => {
            let n = it.files.unwrap_or(1);
            column![
                container(
                    row![
                        icon(Icon::File, 16.0, TAN),
                        one_line(clip(&it.name, 30), 12.5, TEXT, INTER_MEDIUM).width(FILL),
                        one_line(size(it.total_bytes), 12.5, TEXT2, INTER),
                    ]
                    .spacing(10)
                    .align_y(Alignment::Center)
                )
                .padding([12, 14])
                .style(theme::card_r(16.0)),
                t(if n > 1 { format!("{n} files in this torrent") } else { "Single-file torrent".to_string() }, 12.0, TEXT3),
            ]
            .spacing(10)
            .into()
        }
        InspTab::Peers => column![
            kv("Connected", row![health_bars(it.peers), t(it.peers.to_string(), 12.5, TEXT)].spacing(8).align_y(Alignment::Center).into()),
            hline(),
            kv("Listen port", t(s.net.listen_port.map(|p| p.to_string()).unwrap_or_else(|| "—".into()), 12.5, TEXT).into()),
            hline(),
            kv("Bound to", t(s.net.interface.clone().unwrap_or_else(|| "any interface".into()), 12.5, TEXT).into()),
        ]
        .into(),
        InspTab::Trackers => {
            let mut c = Column::new().spacing(8);
            if trackers.is_empty() {
                c = c.push(t("DHT only: this magnet lists no trackers.", 12.5, TEXT2));
            }
            for tr in trackers.iter().take(12) {
                c = c.push(
                    row![container(space()).width(6).height(6).style(theme::dot(TAN)), one_line(clip(tr, 40), 11.5, TEXT2, MONO)]
                        .spacing(8)
                        .align_y(Alignment::Center),
                );
            }
            c.into()
        }
    };

    let hash_short = if it.id.len() > 12 { format!("{}…{}", &it.id[..6], &it.id[it.id.len() - 4..]) } else { it.id.clone() };
    let body = column![
        row![status_chip(it.status), hfill(), icon_button(Icon::X, Message::CloseInspector, false)].align_y(Alignment::Center),
        t(&it.name, 17.0, TEXT).font(INTER_SEMIBOLD).wrapping(Wrapping::WordOrGlyph),
        column![
            row![ts(format!("{pct}%"), 36.0, TEXT), t(of, 12.5, TEXT2)].spacing(10).align_y(Alignment::End),
            bar(s.shown_progress(it), status_fill(it.status), 12.0),
        ]
        .spacing(12),
        row![
            stat(
                "Download",
                row![icon_w(Icon::Down, 14.0, ORANGE_TEXT, 2.2), ts(rate(it.speed), 14.5, ORANGE_TEXT)].spacing(5).align_y(Alignment::Center).into()
            ),
            stat("Peers", ts(it.peers.to_string(), 14.5, TEXT).into()),
        ]
        .spacing(8),
        row![
            stat("Size", ts(size(it.total_bytes), 14.5, TEXT).into()),
            stat("ETA", ts(if eta.is_empty() { "—".into() } else { eta.clone() }, 14.5, TEXT).into()),
        ]
        .spacing(8),
        tabs,
        tab_body,
        column![
            kv("Saved to", one_line(clip(&short_dir(&it.dir), 26), 12.5, TEXT, INTER).into()),
            hline(),
            kv("Info hash", one_line(hash_short, 11.5, TEXT2, MONO).into()),
        ],
        row![
            pill(Some(Icon::Copy), "Copy magnet", Some(Message::CopyMagnet(it.magnet.clone())), theme::tonal, TEXT),
            pill(Some(Icon::Folder), "Open folder", Some(Message::OpenFolder(it.dir.clone())), theme::tonal, TEXT),
        ]
        .spacing(8),
    ]
    .spacing(16);

    container(vscroll(container(body).padding(Padding { bottom: 24.0, ..Padding::ZERO })))
        .padding(Padding { top: 24.0, right: 8.0, bottom: 0.0, left: 22.0 })
        .width(344)
        .height(FILL)
        .style(theme::inspector)
        .into()
}

fn drop_tile(s: &State) -> El<'_> {
    let input = text_input("magnet:… or https://…", &s.magnet_input)
        .on_input(Message::MagnetInput)
        .on_submit(Message::SubmitMagnet)
        .padding([10, 14])
        .size(12.5)
        .font(INTER)
        .style(theme::inset_input);
    let content = column![
        container(center(icon(Icon::File, 28.0, TAN))).width(60).height(60).style(theme::raised_box(20.0)),
        gap(2.0),
        ts("Drop a .torrent here", 15.5, TEXT),
        ts("or paste a link", 15.5, TEXT),
        t("Works anywhere in the window.", 12.5, TEXT2),
        gap(4.0),
        row![input, kbd("⌘V")].spacing(8).align_y(Alignment::Center),
        row![
            pill(Some(Icon::Folder), "Browse…", Some(Message::BrowseTorrent), theme::tonal, TEXT).width(FILL),
            pill(Some(Icon::Plus), "Add link", Some(Message::SubmitMagnet), theme::tonal, TEXT).width(FILL),
        ]
        .spacing(8),
    ]
    .spacing(6)
    .align_x(Alignment::Center);
    stack![
        canvas(Dashed { radius: 24.0, color: TAN }).width(FILL).height(FILL),
        container(content).padding([24, 18]).width(FILL),
    ]
    .width(FILL)
    .height(296)
    .into()
}

fn shortcuts_card<'a>() -> El<'a> {
    let line = |k: &'a str, d: &'a str| -> El<'a> { row![kbd(k), t(d, 12.5, TEXT2)].spacing(10).align_y(Alignment::Center).into() };
    container(
        column![
            ts("Shortcuts", 13.0, TEXT2),
            line("⌘V", "Add the magnet or link on your clipboard"),
            line("Esc", "Close panels and dialogs"),
            line("Click", "Select a download to inspect it"),
        ]
        .spacing(12),
    )
    .padding(18)
    .width(FILL)
    .style(theme::card_r(20.0))
    .into()
}

// ---- search ----------------------------------------------------------------------------------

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

fn seeders_color(r: &TorrentResult, reports: bool) -> Option<Color> {
    if !reports && r.seeders == 0 {
        return None;
    }
    Some(match r.seeders {
        0 => RED_TEXT,
        1..=50 => TAN,
        51..=500 => TEXT,
        _ => GOLD,
    })
}

fn search_view(s: &State, compact: bool) -> El<'_> {
    let qbox = row![
        text_input("Search movies, shows, anime, games, Linux ISOs…", &s.query)
            .on_input(Message::QueryChanged)
            .on_submit(Message::SubmitSearch)
            .padding([15, 20])
            .size(16)
            .font(INTER)
            .style(theme::search_input),
        button(
            row![icon_w(Icon::Search, 17.0, Color::WHITE, 2.2), one_line("Search", 14.5, Color::WHITE, INTER_SEMIBOLD)]
                .spacing(8)
                .align_y(Alignment::Center)
        )
        .padding([15, 24])
        .style(theme::primary)
        .on_press(Message::SubmitSearch),
    ]
    .spacing(10)
    .align_y(Alignment::Center);

    let cats = segmented_sized(
        std::iter::once(None)
            .chain(SourceGroup::ORDER.iter().map(|g| Some(*g)))
            .map(|c| {
                let label = c.map(|g| g.label()).unwrap_or("All").to_string();
                let n = s.searched.as_ref().map(|_| s.category_count(c));
                (c, label, n, s.category == c)
            })
            .collect(),
        Message::Category,
        compact,
    );

    let mut chips = Row::new().spacing(6).align_y(Alignment::Center);
    if !s.sources.is_empty() {
        chips = chips.push(one_line("Sources", 12.5, TEXT2, INTER));
    }
    for src in &s.sources {
        let on = !s.hidden_sources.contains(&src.id);
        let label = src.label.to_uppercase();
        let (inner, style): (El<'_>, Box<dyn Fn(&iced::Theme, button::Status) -> button::Style>) = match &src.status {
            SourceStatus::Ok(n) => (
                row![
                    container(space()).width(6).height(6).style(theme::dot(if on { TAN } else { TEXT3 })),
                    one_line(label, 11.5, if on { TEXT } else { TEXT3 }, INTER_SEMIBOLD),
                    one_line(n.to_string(), 11.5, TEXT2, INTER_MEDIUM)
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
                Box::new(theme::chip_btn(TEXT, on)),
            ),
            SourceStatus::Pending => (
                row![
                    container(space()).width(6).height(6).style(theme::dot(TEXT3)),
                    one_line(label, 11.5, TEXT2, INTER_SEMIBOLD),
                    one_line("…", 11.5, TEXT3, INTER_MEDIUM)
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
                Box::new(theme::chip_btn(TEXT2, on)),
            ),
            SourceStatus::Offline(_) => (
                row![
                    icon_w(Icon::Refresh, 11.0, RED_TEXT, 2.2),
                    one_line(label, 11.5, RED_TEXT, INTER_SEMIBOLD),
                    one_line("offline", 11.5, alpha(RED_TEXT, 0.75), INTER_MEDIUM)
                ]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
                Box::new(|_: &iced::Theme, _| button::Style {
                    background: Some(alpha(RED, 0.12).into()),
                    text_color: RED_TEXT,
                    border: iced::Border { color: alpha(RED, 0.4), width: 1.0, radius: R_PILL.into() },
                    ..Default::default()
                }),
            ),
        };
        chips = chips.push(button(inner).padding([4, 10]).style(style).on_press(Message::ToggleSource(src.id.clone())));
    }
    let visible = s.visible_results();
    let count: El<'_> = if s.searching {
        one_line(format!("Searching… {} so far", visible.len()), 13.0, ORANGE_TEXT, INTER_SEMIBOLD).into()
    } else if s.searched.is_some() {
        one_line(format!("{} results", visible.len()), 13.0, TEXT, INTER_SEMIBOLD).into()
    } else {
        space().into()
    };
    // chips wrap onto a second line rather than push the count off the edge
    let meta = row![container(chips.wrap().vertical_spacing(6.0)).width(FILL), count].spacing(12).align_y(Alignment::Center);

    let table: El<'_> = if s.searched.is_none() {
        let action: El<'_> = if s.prefs.recent.is_empty() {
            pill(Some(Icon::Plus), "Paste a magnet", Some(Message::OpenAdd), theme::tonal, TEXT).into()
        } else {
            let mut pills = Row::new().spacing(6);
            for q in s.prefs.recent.iter().take(4) {
                pills = pills.push(
                    button(one_line(clip(q, 22), 12.5, TEXT2, INTER_MEDIUM))
                        .padding([6, 14])
                        .style(|t, st| theme::chip_btn(TEXT2, true)(t, st))
                        .on_press(Message::RecentSearch(q.clone())),
                );
            }
            container(pills.wrap()).center_x(FILL).into()
        };
        container(empty_state(
            Icon::Search,
            "Search every source at once",
            "Movies, TV, anime and games from all your sources, merged and ranked by health. Paste a magnet to skip the search.",
            Some(action),
        ))
        .width(FILL)
        .height(FILL)
        .style(theme::card)
        .into()
    } else if visible.is_empty() {
        let (title, body) = if s.searching {
            ("Searching…", "Results stream in as each source answers.")
        } else {
            ("No results", "Try fewer words, another category, or check the offline sources.")
        };
        container(empty_state(Icon::Search, title, body, None)).width(FILL).height(FILL).style(theme::card).into()
    } else {
        results_table(s, visible)
    };

    let hints = row![
        kbd("Enter"),
        t("search", 12.5, TEXT2),
        gap(8.0),
        kbd("⌘V"),
        t("paste a magnet", 12.5, TEXT2),
        gap(8.0),
        one_line("Click rows to pick several", 12.5, TEXT2, INTER),
        hfill(),
        one_line("Duplicates merged", 12.5, TEXT3, INTER),
    ]
    .spacing(6)
    .align_y(Alignment::Center);

    let center_col = column![qbox, cats, meta, table, fit(hints)]
        .spacing(16)
        .padding(Padding { top: 28.0, right: 28.0, bottom: 16.0, left: 32.0 })
        .width(FILL);

    if compact && s.marked.is_empty() {
        return center_col.into();
    }
    let mut right = Column::new().spacing(16);
    if !compact {
        right = right.push(drop_tile(s));
    }
    if !s.marked.is_empty() {
        right = right.push(batch_tray(s));
    }
    if !s.prefs.recent.is_empty() {
        let mut pills = Row::new().spacing(6);
        for q in s.prefs.recent.iter().take(6) {
            pills = pills.push(
                button(one_line(clip(q, 22), 12.0, TEXT2, INTER_MEDIUM))
                    .padding([5, 12])
                    .style(|t, st| theme::chip_btn(TEXT2, true)(t, st))
                    .on_press(Message::RecentSearch(q.clone())),
            );
        }
        if !compact {
            right = right.push(column![ts("Recent searches", 12.5, TEXT2), pills.wrap()].spacing(10));
        }
    }
    let right_col = container(vscroll(right)).padding(Padding { top: 28.0, right: 10.0, bottom: 20.0, left: 20.0 }).width(292).height(FILL).style(theme::inspector);
    row![center_col, right_col].into()
}

fn results_table<'a>(s: &'a State, rows: Vec<&'a TorrentResult>) -> El<'a> {
    let (key, desc) = s.sort;
    let head = |label: &'a str, k: SortKey, w: Length, right: bool| -> El<'a> {
        let on = key == k;
        let mut r = Row::new().spacing(3).align_y(Alignment::Center).push(one_line(label, 12.0, if on { TEXT } else { TEXT2 }, INTER_SEMIBOLD));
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
            head("Name", SortKey::Name, FILL, false),
            head("Size", SortKey::Size, Length::Fixed(70.0), true),
            head("Seeders", SortKey::Seeders, Length::Fixed(72.0), true),
            head("Leech", SortKey::Leechers, Length::Fixed(46.0), true),
            head("Age", SortKey::Age, Length::Fixed(42.0), true),
            space().width(66),
        ]
        .spacing(8)
        .align_y(Alignment::Center),
    )
    // left = row inset 6 + button 12 + line 6; right = button 12 (rows use a
    // floating scrollbar, so no rail shifts them)
    .padding(Padding { top: 12.0, bottom: 12.0, left: 24.0, right: 12.0 })
    .style(|_| container::Style {
        background: Some(mix(SURFACE, BG, 0.4).into()),
        border: iced::Border { radius: iced::border::Radius::default().top(R_CARD), ..Default::default() },
        ..Default::default()
    });

    let query = s.searched.clone().unwrap_or_default();
    let mut col = Column::new().spacing(2);
    for r in rows {
        let marked = s.is_marked(&r.info_hash);
        let reports = !matches!(r.source.as_str(), "fitgirl" | "subsplease");
        let dead = reports && r.seeders == 0;
        let (rest, hit) = if dead { (TEXT3, TEXT2) } else { (TEXT2, TEXT) };
        let mut name = Row::new()
            .spacing(10)
            .align_y(Alignment::Center)
            .push(
                container(one_line(s.source_label(&r.source).to_uppercase(), 10.5, TAN, INTER_SEMIBOLD))
                    .padding([2, 8])
                    .style(theme::outline_chip(TAN, RAISED)),
            )
            .push({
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
        if dead {
            name = name.push(chip("No seeders", RED_TEXT, None));
        }
        let name: El<'a> = match s.also.get(&r.info_hash).filter(|n| **n > 0) {
            Some(n) => column![
                name,
                container(one_line(format!("also on {n} more source{}", if *n == 1 { "" } else { "s" }), 11.5, TAN, INTER_MEDIUM))
                    .padding(Padding { left: 2.0, ..Padding::ZERO }),
            ]
            .spacing(3)
            .into(),
            None => name.into(),
        };
        let seeds: El<'a> = match seeders_color(r, reports) {
            Some(c) => row![container(space()).width(7).height(7).style(theme::dot(c)), one_line(thousands(r.seeders as u64), 13.0, c, INTER_SEMIBOLD)]
                .spacing(6)
                .align_y(Alignment::Center)
                .into(),
            None => one_line("—", 13.0, TEXT3, INTER).into(),
        };
        let cell = |e: El<'a>, w: f32| -> El<'a> { container(e).width(w).align_x(Horizontal::Right).into() };
        let line = row![
            check_box(marked),
            container(name).width(FILL).clip(true),
            cell(one_line(size(r.size_bytes), 13.0, TEXT2, INTER).into(), 70.0),
            cell(seeds, 72.0),
            cell(one_line(if reports { r.leechers.to_string() } else { "—".into() }, 13.0, TEXT2, INTER).into(), 46.0),
            cell(one_line(age(r.added), 13.0, TEXT2, INTER).into(), 42.0),
            if s.hovered_result.as_deref() == Some(&r.info_hash) || marked {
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
            } else {
                El::from(space().width(66))
            },
        ]
        .spacing(8)
        .align_y(Alignment::Center);
        let line = container(line).padding(Padding { left: 6.0, ..Padding::ZERO });
        let row_btn = button(line).padding([7, 12]).width(FILL).style(theme::row_btn(marked)).on_press(Message::ToggleMark(r.info_hash.clone()));
        col = col.push(
            mouse_area(row_btn).on_enter(Message::HoverResult(r.info_hash.clone())).on_exit(Message::UnhoverResult(r.info_hash.clone())),
        );
    }
    // floating rail: columns stay under their headers with or without overflow
    let rows = scrollable(container(col).padding(Padding { top: 6.0, right: 0.0, bottom: 8.0, left: 6.0 }))
        .direction(scrollable::Direction::Vertical(scrollable::Scrollbar::new().width(6).scroller_width(6)))
        .style(theme::scroll)
        .height(FILL);
    container(column![header, hline(), rows])
    .width(FILL)
    .height(FILL)
    .style(theme::card)
    .into()
}

fn batch_tray(s: &State) -> El<'_> {
    let n = s.marked.len();
    let mut list = Column::new().spacing(7);
    for r in s.marked.iter().take(5) {
        list = list.push(row![fit(one_line(clip(&r.name, 23), 12.5, TEXT2, INTER)), one_line(size(r.size_bytes), 12.5, TEXT2, INTER)].spacing(10));
    }
    if n > 5 {
        list = list.push(t(format!("and {} more", n - 5), 12.0, TEXT3));
    }
    let free = s.disk.map(|(f, _)| format!(" · {} free", size(f))).unwrap_or_default();
    let label = format!("Download {n}");
    container(
        column![
            row![
                container(center(one_line(n.to_string(), 11.5, Color::WHITE, INTER_SEMIBOLD))).width(22).height(22).style(theme::dot(ORANGE)),
                ts("Ready to download", 14.0, TEXT),
                hfill(),
                button(one_line("Clear", 12.5, TEXT2, INTER_MEDIUM)).padding([2, 6]).style(theme::link_btn).on_press(Message::ClearMarks),
            ]
            .spacing(10)
            .align_y(Alignment::Center),
            list,
            hline(),
            row![t("Total", 12.5, TEXT2), hfill(), ts(size(s.marked_total()), 13.0, TEXT)],
            button(
                container(row![icon_w(Icon::Down, 16.0, Color::WHITE, 2.2), one_line(label, 14.0, Color::WHITE, INTER_SEMIBOLD)].spacing(8).align_y(Alignment::Center))
                    .center_x(FILL)
            )
            .padding([12, 16])
            .width(FILL)
            .style(theme::primary)
            .on_press(Message::DownloadMarked),
            container(
                row![icon(Icon::Folder, 13.0, TEXT3), one_line(format!("to {}{free}", clip(&short_dir(&s.prefs.download_dir.to_string_lossy()), 22)), 12.0, TEXT3, INTER)]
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
    let sub: El<'_> = rich_text(vec![
        sp(format!("{} seeding", s.seeding_count()), TEXT2, INTER),
        sp("  ·  ", TEXT3, INTER),
        sp(format!("{} up", rate(s.total_up())), TAN, INTER_SEMIBOLD),
        sp(format!("  ·  {} uploaded in total", size(uploaded)), TEXT2, INTER),
    ])
    .size(13)
    .into();
    let list: El<'_> = if s.seeds.is_empty() {
        empty_state(Icon::Up, "Nothing seeding yet", "Finished downloads land here and give back to the swarm.", None)
    } else {
        let mut col = Column::new().spacing(10);
        for sd in &s.seeds {
            col = col.push(seed_card(s, sd));
        }
        vscroll(container(col).padding(Padding { bottom: 24.0, ..Padding::ZERO })).height(FILL).into()
    };
    column![header("Seeding", sub, None), list]
        .spacing(22)
        .padding(Padding { top: 30.0, right: 18.0, bottom: 0.0, left: 32.0 })
        .into()
}

fn seed_card<'a>(s: &'a State, sd: &'a SeedItem) -> El<'a> {
    let (chip_el, tint): (El<'a>, Color) = match sd.status {
        SeedStatus::Seeding => (chip("Seeding", TAN, Some(Icon::Up)), TAN),
        SeedStatus::Paused => (chip("Paused", TAN, Some(Icon::Pause)), TAN),
        SeedStatus::Missing => (chip("Files missing", RED_TEXT, Some(Icon::Alert)), RED),
    };
    let ratio = if sd.size_bytes > 0 { sd.uploaded as f64 / sd.size_bytes as f64 } else { 0.0 };
    let dot = || container(space()).width(3).height(3).style(theme::dot(TEXT3));
    let mut meta = row![
        one_line(size(sd.size_bytes), 12.5, TEXT2, INTER),
        dot(),
        one_line(format!("{} uploaded", size(sd.uploaded)), 12.5, TEXT2, INTER),
        dot(),
        one_line(format!("ratio {ratio:.2}"), 12.5, TEXT2, INTER),
    ]
    .spacing(8)
    .align_y(Alignment::Center);
    if sd.status == SeedStatus::Seeding {
        meta = meta.push(dot()).push(health_bars(sd.peers)).push(one_line(format!("{} peers", sd.peers), 12.5, TEXT2, INTER));
    }
    if let Some(src) = &sd.source {
        meta = meta.push(dot()).push(one_line(s.source_label(src), 12.5, TEXT2, INTER));
    }
    let right: El<'a> = if sd.status == SeedStatus::Seeding {
        let (n, u) = rate_parts(sd.upload_speed);
        row![icon_w(Icon::Up, 15.0, TAN, 2.2), one_line(n, 17.0, TAN, INTER_SEMIBOLD), one_line(u, 11.5, TEXT2, INTER_MEDIUM)]
            .spacing(4)
            .align_y(Alignment::Center)
            .into()
    } else {
        space().into()
    };
    let toggle = match sd.status {
        SeedStatus::Seeding => icon_button(Icon::Pause, Message::ToggleSeed(sd.id.clone()), false),
        _ => icon_button(Icon::Play, Message::ToggleSeed(sd.id.clone()), false),
    };
    container(
        row![
            container(center(icon(Icon::Up, 22.0, if sd.status == SeedStatus::Missing { RED_TEXT } else { tint })))
                .width(48)
                .height(48)
                .style(move |t: &iced::Theme| if sd.status == SeedStatus::Missing { theme::tile(RED)(t) } else { theme::raised_box(R_TILE)(t) }),
            column![row![ell(sd.name.clone(), 14.0, TEXT, INTER_MEDIUM), chip_el].spacing(10).align_y(Alignment::Center), fit(meta)]
                .spacing(6)
                .width(FILL),
            right,
            row![
                toggle,
                icon_button(Icon::Folder, Message::OpenFolder(sd.dir.clone()), false),
                icon_button(Icon::Copy, Message::CopyMagnet(sd.magnet.clone()), false),
                icon_button(Icon::Trash, Message::AskRemove(sd.id.clone()), false),
            ]
            .spacing(6),
        ]
        .spacing(16)
        .align_y(Alignment::Center),
    )
    .padding([16, 18])
    .style(theme::card)
    .into()
}

fn history_row<'a>(s: &'a State, h: &'a HistoryItem, full: bool) -> El<'a> {
    let seeding = s.seeds.iter().any(|x| x.id == h.id && x.status == SeedStatus::Seeding);
    let mut r = row![
        container(center(icon_w(Icon::Check, 12.0, GOLD, 2.8))).width(22).height(22).style(theme::dot(alpha(GOLD, 0.14))),
        one_line(clip(&h.name, if full { 70 } else { 52 }), 13.5, TEXT, INTER).width(FILL),
    ]
    .spacing(12)
    .align_y(Alignment::Center);
    if let Some(src) = h.source.as_deref().filter(|_| full) {
        r = r.push(one_line(s.source_label(src), 12.0, TEXT3, INTER));
    }
    r = r
        .push(container(one_line(size(h.size_bytes), 12.5, TEXT2, INTER)).width(80).align_x(Horizontal::Right))
        .push(container(one_line(ago_ms(h.completed_at), 12.0, TEXT2, INTER)).width(96).align_x(Horizontal::Right));
    if full {
        let mut acts = Row::new().spacing(6);
        if !seeding {
            acts = acts.push(icon_button(Icon::Up, Message::StartSeed(h.id.clone()), false));
        }
        acts = acts
            .push(icon_button(Icon::Folder, Message::OpenFolder(h.dir.clone()), false))
            .push(icon_button(Icon::Copy, Message::CopyMagnet(h.magnet.clone()), false))
            .push(icon_button(Icon::X, Message::RemoveHistory(h.id.clone()), false));
        r = r.push(acts);
    }
    container(r).padding(if full { [10, 16] } else { [10, 12] }).into()
}

fn history_view(s: &State) -> El<'_> {
    let total: u64 = s.history.iter().map(|h| h.size_bytes).sum();
    let sub: El<'_> = t(format!("{} finished downloads · {}", s.history.len(), size(total)), 13.0, TEXT2).into();
    let action: Option<El<'_>> =
        (!s.history.is_empty()).then(|| pill(Some(Icon::Trash), "Clear history", Some(Message::AskClearHistory), theme::ghost, TEXT2).into());
    let body: El<'_> = if s.history.is_empty() {
        empty_state(Icon::History, "No history yet", "Finished downloads are listed here, newest first.", None)
    } else {
        let mut col = Column::new();
        for (i, h) in s.history.iter().enumerate() {
            if i > 0 {
                col = col.push(hline());
            }
            col = col.push(history_row(s, h, true));
        }
        vscroll(container(container(col).padding([4, 4]).style(theme::card)).padding(Padding { bottom: 24.0, ..Padding::ZERO }))
            .height(FILL)
            .into()
    };
    column![header("History", sub, action), body]
        .spacing(22)
        .padding(Padding { top: 30.0, right: 18.0, bottom: 0.0, left: 32.0 })
        .into()
}

// ---- settings ---------------------------------------------------------------------------------

fn settings_view(s: &State) -> El<'_> {
    fn field<'a>(label: &'static str, hint: &'static str, input: El<'a>) -> El<'a> {
        column![tm(label, 13.5, TEXT), input, t(hint, 12.0, TEXT3)].spacing(8).into()
    }
    let inp = |ph: &'static str, v: &str, f: fn(String) -> Message| -> El<'static> {
        text_input(ph, v).on_input(f).on_submit(Message::SaveSettings).padding([11, 16]).size(14).font(INTER).style(theme::input).into()
    };
    fn section<'a>(ic: Icon, title: &'static str, body: El<'a>) -> El<'a> {
        container(
            column![row![icon_w(ic, 18.0, TAN, 2.0), ts(title, 16.0, TEXT)].spacing(10).align_y(Alignment::Center), body].spacing(18),
        )
        .padding(24)
        .width(FILL)
        .style(theme::card)
        .into()
    }
    let f = &s.form;
    let downloads = column![
        field(
            "Download folder",
            "New downloads are saved here. Shared with the torust terminal app.",
            row![
                inp("~/Downloads/torust", &f.download_dir, Message::FormDir),
                pill(Some(Icon::Folder), "Browse…", Some(Message::PickDir), theme::tonal, TEXT)
            ]
            .spacing(10)
            .align_y(Alignment::Center)
            .into()
        ),
        field(
            "Max active downloads",
            "0 = unlimited. Extra downloads wait in the queue. Applies after a restart.",
            container(inp("3", &f.max_downloads, Message::FormMax)).width(140).into()
        ),
    ]
    .spacing(20);
    let seeding = field(
        "Seed time for new downloads",
        "Empty = seed until you stop it. Examples: 30m, 2h, 1d.",
        container(inp("Forever", &f.seed_time, Message::FormSeedTime)).width(220).into(),
    );
    let network = column![
        field(
            "VPN interface",
            "Bind every connection to this interface (e.g. wg0, utun4, tun0). Torrents pause if it goes down. Empty = any.",
            container(inp("Any interface", &f.vpn_interface, Message::FormIface)).width(260).into()
        ),
        row![t("Now:", 12.5, TEXT2), vpn_badge(s)].spacing(10).align_y(Alignment::Center),
    ]
    .spacing(14);
    let trackers = field(
        "Extra trackers",
        "Added to every public torrent. Separate with spaces or commas (udp, http, https, wss).",
        inp("udp://tracker.example.org:1337/announce", &f.trackers, Message::FormTrackers),
    );
    let privacy: El<'_> = t("No telemetry, no ads, no accounts. torust only talks to the search sources you use and to torrent peers.", 13.0, TEXT2).into();

    let mut col = column![
        header("Settings", t("Saved to torust's config folder", 13.0, TEXT2).into(), None),
        section(Icon::Down, "Downloads", downloads.into()),
        section(Icon::Up, "Seeding", seeding),
        section(Icon::Globe, "Direct downloads", integration::http_settings(s, field)),
        section(Icon::Shield, "Network", network.into()),
        section(Icon::Peers, "Trackers", trackers),
        section(Icon::Check, "Privacy", privacy),
    ]
    .spacing(16)
    .max_width(760);
    col = col.push(gap(4.0));
    // The save bar stays in view (a change far down the page is never lost
    // below the fold); it says when something is unsaved.
    let dirty = s.settings_dirty();
    let note: El<'_> = match &s.form_error {
        Some(e) => row![icon_w(Icon::Alert, 15.0, RED_TEXT, 2.0), container(t(e, 13.0, RED_TEXT)).width(FILL)]
            .spacing(8)
            .align_y(Alignment::Center)
            .width(FILL)
            .into(),
        None if dirty => row![container(space()).width(8).height(8).style(theme::dot(ORANGE)), t("Unsaved changes", 13.0, TEXT)]
            .spacing(10)
            .align_y(Alignment::Center)
            .width(FILL)
            .into(),
        None => container(t("All changes saved. A new download folder applies as soon as you pick it.", 12.5, TEXT3)).width(FILL).into(),
    };
    let save_bar = container(
        container(
            row![note, pill(Some(Icon::Check), "Save settings", dirty.then_some(Message::SaveSettings), theme::primary, Color::WHITE)]
                .spacing(12)
                .align_y(Alignment::Center),
        )
        .max_width(760),
    )
    .padding(Padding { top: 12.0, right: 24.0, bottom: 12.0, left: 32.0 })
    .width(FILL)
    .style(theme::save_bar);
    column![
        vscroll(container(col).padding(Padding { top: 30.0, right: 24.0, bottom: 20.0, left: 32.0 })).height(FILL),
        save_bar,
    ]
    .height(FILL)
    .into()
}
