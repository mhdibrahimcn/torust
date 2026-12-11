//! Colors, fonts and per-widget style functions. Every color lives here.
//!
//! AMOLED black: a true black window, grey-black panels one tonal step apart
//! (lighter = higher), and one orange accent kept for the main action, the
//! active download's progress and focus. Everything else is neutral.
//!
//! One radius scale: 6 (checkboxes, kbd), 10 (segment items, tree rows, small
//! chips), 14 (buttons, inputs, list rows, cards inside a modal), 20 (lists,
//! panels, settings cards), 24 (modals) and a full pill only for progress
//! bars, dots and round icon buttons. Inner radius = outer minus padding.
use iced::border::{Border, Radius};
use iced::font::{Family, Weight};
use iced::widget::{button, container, progress_bar, scrollable, svg, text_input};
use iced::{color, Background, Color, Font, Shadow, Theme, Vector};

pub const BG: Color = color!(0x000000);
pub const SIDE: Color = color!(0x0a0a0a);
pub const SURFACE: Color = color!(0x111111);
pub const RAISED: Color = color!(0x1a1a1a);
pub const HOVER: Color = color!(0x222222);
pub const MODAL: Color = color!(0x141414);
pub const LINE: Color = color!(0x262626);
pub const LINE_SOFT: Color = color!(0x1c1c1c);
pub const TRACK: Color = color!(0x262626);
/// The edge of a selected list row.
pub const SELECT_LINE: Color = color!(0x333333);
/// The active item in a segmented control, one step over a hovered one.
pub const LIFT: Color = color!(0x2c2c2c);
/// An unticked checkbox's outline (real and placeholder rows alike).
pub const CHECK_LINE: Color = color!(0x4a4a4a);
/// Placeholder rows while a list loads.
pub const SKELETON_BAR: Color = color!(0x222222);
/// The shine that crosses a loading placeholder.
pub const SKELETON_SHINE: Color = color!(0x484848);
/// The "connecting" network glyph: unlit spokes and end nodes.
pub const SPOKE_OFF: Color = color!(0x333333);
pub const NODE_OFF: Color = color!(0x2a2a2a);
/// A finished row's green flash at its brightest.
pub const FLASH: Color = color!(0x17301f);

pub const TEXT: Color = color!(0xededed);
pub const TEXT2: Color = color!(0xb3b3b3);
/// Tertiary text: 5.7:1 on SURFACE, still readable for hints and meta lines.
pub const TEXT3: Color = color!(0x8c8c8c);

pub const ACCENT: Color = color!(0xf26a1b);
/// Accent for small text and thin strokes.
pub const ACCENT_TEXT: Color = color!(0xff8a4c);
/// Ink on an accent fill (6.1:1; white on this orange is only ~3:1).
pub const ON_ACCENT: Color = color!(0x1a0e06);
/// Upload rates.
pub const TEAL: Color = color!(0x5cc2b2);
/// Done, connected.
pub const GREEN: Color = color!(0x62c08f);
pub const RED: Color = color!(0xe5484d);
pub const RED_TEXT: Color = color!(0xff7b7f);
/// Strings in the terminal-style snippets (JSON keys use GREEN).
pub const AMBER: Color = color!(0xe8b36a);
/// A terminal-style snippet: a step under the card, a hairline round it.
pub const TERM_BG: Color = color!(0x0a0a0a);
pub const TERM_LINE: Color = color!(0x1f1f1f);
/// A switch that is off.
pub const SWITCH_OFF: Color = color!(0x3a3a3a);

pub const R_XS: f32 = 6.0;
pub const R_SM: f32 = 10.0;
pub const R_MD: f32 = 14.0;
pub const R_LG: f32 = 20.0;
pub const R_XL: f32 = 24.0;
pub const R_PILL: f32 = 999.0;

pub const INTER: Font = Font { family: Family::Name("Inter"), ..Font::DEFAULT };
pub const INTER_MEDIUM: Font = Font { family: Family::Name("Inter"), weight: Weight::Medium, ..Font::DEFAULT };
pub const INTER_SEMIBOLD: Font = Font { family: Family::Name("Inter"), weight: Weight::Semibold, ..Font::DEFAULT };
pub const MONO: Font = Font::MONOSPACE;

pub const FONT_REGULAR: &[u8] = include_bytes!("../assets/fonts/Inter-Regular.ttf");
pub const FONT_MEDIUM: &[u8] = include_bytes!("../assets/fonts/Inter-Medium.ttf");
pub const FONT_SEMIBOLD: &[u8] = include_bytes!("../assets/fonts/Inter-SemiBold.ttf");

pub fn theme() -> Theme {
    Theme::custom(
        "torust",
        iced::theme::Palette { background: BG, text: TEXT, primary: ACCENT, success: GREEN, warning: TEXT2, danger: RED },
    )
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

fn border(color: Color, width: f32, radius: f32) -> Border {
    Border { color, width, radius: Radius::from(radius) }
}

// ---- containers -------------------------------------------------------------

pub fn bg(c: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(c.into()), ..Default::default() }
}

pub fn window(_: &Theme) -> container::Style {
    container::Style { background: Some(BG.into()), text_color: Some(TEXT), ..Default::default() }
}

pub fn sidebar(_: &Theme) -> container::Style {
    container::Style { background: Some(SIDE.into()), ..Default::default() }
}

pub fn status_bar(_: &Theme) -> container::Style {
    container::Style { background: Some(BG.into()), ..Default::default() }
}

/// Settings' save bar, pinned under the scrolling page.
pub fn save_bar(_: &Theme) -> container::Style {
    container::Style { background: Some(BG.into()), ..Default::default() }
}

/// A raised panel beside the list (inspector, search side column).
pub fn panel(_: &Theme) -> container::Style {
    container::Style { background: Some(SURFACE.into()), border: border(Color::TRANSPARENT, 0.0, R_LG), ..Default::default() }
}

/// A list or settings card: one surface step over the black window.
pub fn card(t: &Theme) -> container::Style {
    card_r(R_LG)(t)
}

pub fn card_r(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(SURFACE.into()), border: border(Color::TRANSPARENT, 0.0, radius), ..Default::default() }
}

/// A well inside a modal or card: back down to black (file tree, folder, URL).
pub fn well(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(BG.into()), border: border(Color::TRANSPARENT, 0.0, radius), ..Default::default() }
}

pub fn raised_box(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(RAISED.into()), border: border(Color::TRANSPARENT, 0.0, radius), ..Default::default() }
}

pub fn batch_tray(_: &Theme) -> container::Style {
    container::Style { background: Some(RAISED.into()), border: border(LINE, 1.0, R_LG), ..Default::default() }
}

pub fn modal(_: &Theme) -> container::Style {
    container::Style {
        background: Some(MODAL.into()),
        border: border(LINE, 1.0, R_XL),
        shadow: Shadow { color: alpha(Color::BLACK, 0.45), offset: Vector::new(0.0, 18.0), blur_radius: 48.0 },
        ..Default::default()
    }
}

pub fn scrim(_: &Theme) -> container::Style {
    container::Style { background: Some(Color::from_rgba8(5, 6, 8, 0.66).into()), ..Default::default() }
}

pub fn toast(error: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(RAISED.into()),
        text_color: Some(TEXT),
        border: border(if error { alpha(RED, 0.5) } else { LINE }, 1.0, R_MD),
        shadow: Shadow { color: alpha(Color::BLACK, 0.4), offset: Vector::new(0.0, 6.0), blur_radius: 18.0 },
        ..Default::default()
    }
}

/// Shown over the whole window while a file is dragged over it: a solid black scrim.
pub fn drop_overlay(_: &Theme) -> container::Style {
    container::Style { background: Some(BG.into()), ..Default::default() }
}

pub fn hairline(_: &Theme) -> container::Style {
    container::Style { background: Some(LINE_SOFT.into()), ..Default::default() }
}

/// An empty checkbox outline in a placeholder row.
pub fn skeleton_box(t: &Theme) -> container::Style {
    checkbox(false)(t)
}

/// An 18 px checkbox: a light fill when ticked (selection stays neutral),
/// a grey outline when not.
pub fn checkbox(on: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: on.then_some(TEXT.into()),
        border: border(if on { TEXT } else { CHECK_LINE }, 1.5, R_XS),
        ..Default::default()
    }
}

pub fn dot(c: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(c.into()), border: border(Color::TRANSPARENT, 0.0, R_PILL), ..Default::default() }
}

/// A hollow dot (queued).
pub fn ring(c: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { border: border(c, 1.5, R_PILL), ..Default::default() }
}

/// A command or config snippet, like a small terminal window.
pub fn terminal(_: &Theme) -> container::Style {
    container::Style { background: Some(TERM_BG.into()), border: border(TERM_LINE, 1.0, R_SM), ..Default::default() }
}

/// A switch's track: orange when on; greyed when it can't be changed.
pub fn switch_track(on: bool, live: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| {
        let c = if on { ACCENT } else { SWITCH_OFF };
        let c = if live { c } else { alpha(c, 0.45) };
        container::Style { background: Some(c.into()), border: border(Color::TRANSPARENT, 0.0, R_PILL), ..Default::default() }
    }
}

pub fn kbd(_: &Theme) -> container::Style {
    container::Style { background: Some(BG.into()), border: border(LINE, 1.0, R_XS), text_color: Some(TEXT2), ..Default::default() }
}

// ---- buttons ------------------------------------------------------------------

fn btn(bgc: Option<Color>, fg: Color, line: Option<Color>, radius: f32) -> button::Style {
    button::Style {
        background: bgc.map(Background::Color),
        text_color: fg,
        border: border(line.unwrap_or(Color::TRANSPARENT), if line.is_some() { 1.0 } else { 0.0 }, radius),
        shadow: Shadow::default(),
        snap: true,
    }
}

fn hovered(s: button::Status) -> bool {
    matches!(s, button::Status::Hovered | button::Status::Pressed)
}

/// Held down: one step darker than at rest (the button also sinks, see
/// `view::fx::sink`).
fn pressed(s: button::Status) -> bool {
    s == button::Status::Pressed
}

/// The background of a neutral control while it is held down.
pub const PRESS: Color = color!(0x151515);

/// The one filled accent button per surface; dark ink on orange.
pub fn primary(_: &Theme, s: button::Status) -> button::Style {
    match s {
        button::Status::Hovered => btn(Some(color!(0xff7b2e)), ON_ACCENT, None, R_MD),
        button::Status::Pressed => btn(Some(color!(0xd95a10)), ON_ACCENT, None, R_MD),
        button::Status::Disabled => btn(Some(RAISED), TEXT3, None, R_MD),
        button::Status::Active => btn(Some(ACCENT), ON_ACCENT, None, R_MD),
    }
}

/// The "Add download" header button.
pub fn fab(t: &Theme, s: button::Status) -> button::Style {
    primary(t, s)
}

/// Neutral raised button.
pub fn tonal(_: &Theme, s: button::Status) -> button::Style {
    let c = match s {
        button::Status::Hovered => HOVER,
        button::Status::Pressed => PRESS,
        _ => RAISED,
    };
    let fg = if s == button::Status::Disabled { TEXT3 } else { TEXT };
    btn(Some(c), fg, None, R_MD)
}

pub fn ghost(_: &Theme, s: button::Status) -> button::Style {
    if pressed(s) {
        btn(Some(PRESS), TEXT2, None, R_MD)
    } else if hovered(s) {
        btn(Some(RAISED), TEXT, None, R_MD)
    } else {
        btn(None, TEXT2, None, R_MD)
    }
}

pub fn danger(_: &Theme, s: button::Status) -> button::Style {
    let c = match s {
        button::Status::Hovered => color!(0xf05a5f),
        button::Status::Pressed => color!(0xc93b40),
        _ => RED,
    };
    btn(Some(c), Color::WHITE, None, R_MD)
}

/// Round icon button; `accent` warms its hover (the download action).
pub fn icon_btn(accent: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| match (hovered(s), accent) {
        (true, true) if pressed(s) => btn(Some(alpha(ACCENT, 0.10)), ACCENT_TEXT, None, R_PILL),
        (true, false) if pressed(s) => btn(Some(color!(0x222222)), TEXT, None, R_PILL),
        (true, true) => btn(Some(alpha(ACCENT, 0.18)), ACCENT_TEXT, None, R_PILL),
        (true, false) => btn(Some(color!(0x363636)), TEXT, None, R_PILL),
        _ => btn(Some(LIFT), TEXT2, None, R_PILL),
    }
}

/// A sidebar item: hover is one full step over the sidebar, the active one
/// a step more, no accent.
pub fn nav(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        if pressed(s) {
            btn(Some(PRESS), TEXT, None, R_MD)
        } else if active {
            btn(Some(HOVER), TEXT, None, R_MD)
        } else if hovered(s) {
            btn(Some(RAISED), TEXT, None, R_MD)
        } else {
            btn(None, TEXT2, None, R_MD)
        }
    }
}

/// Segment inside a segmented control (the control is a SURFACE box, r 14, pad 4).
pub fn segment(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        if pressed(s) && !active {
            btn(Some(PRESS), TEXT, None, R_SM)
        } else if active {
            btn(Some(LIFT), TEXT, None, R_SM)
        } else if hovered(s) {
            btn(Some(RAISED), TEXT, None, R_SM)
        } else {
            btn(None, TEXT2, None, R_SM)
        }
    }
}

/// The box behind a segmented control: SURFACE on the window, BG inside a panel.
pub fn segments_box(c: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(c.into()), border: border(Color::TRANSPARENT, 0.0, R_MD), ..Default::default() }
}

/// A row in a list container. Hover lifts it one full tonal step (RAISED,
/// the same as `hover_row`); selection one more, with a faint neutral edge.
/// `tint` (0..1) mixes in green: a download's finish flash.
pub fn row_item_tint(selected: bool, tint: f32) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |t, s| {
        let mut st = row_item_base(selected)(t, s);
        if tint > 0.0 {
            let base = match st.background {
                Some(Background::Color(c)) => c,
                _ => SURFACE,
            };
            st.background = Some(mix(base, FLASH, tint.min(1.0)).into());
        }
        st
    }
}

/// `a` to `b` by `t` (0..1), opaque.
pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color::from_rgb(a.r + (b.r - a.r) * t, a.g + (b.g - a.g) * t, a.b + (b.b - a.b) * t)
}

fn row_item_base(selected: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        if pressed(s) {
            btn(Some(if selected { RAISED } else { PRESS }), TEXT, selected.then_some(SELECT_LINE), R_MD)
        } else if selected {
            btn(Some(HOVER), TEXT, Some(SELECT_LINE), R_MD)
        } else if hovered(s) {
            btn(Some(RAISED), TEXT, None, R_MD)
        } else {
            btn(None, TEXT, None, R_MD)
        }
    }
}

/// A search-result row (flat; hovered RAISED like every list row, marked a step more).
pub fn row_btn(marked: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        let bgc = match (marked, hovered(s)) {
            _ if pressed(s) => Some(PRESS),
            (true, _) => Some(HOVER),
            (false, true) => Some(RAISED),
            _ => None,
        };
        btn(bgc, TEXT, None, R_MD)
    }
}

/// A file / folder row in the picker's tree.
pub fn tree_row(_: &Theme, s: button::Status) -> button::Style {
    let bgc = if pressed(s) { Some(PRESS) } else { hovered(s).then_some(RAISED) };
    btn(bgc, TEXT, None, R_SM)
}

/// A filter chip (search sources, recent searches).
pub fn chip_btn(on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        let bgc = if pressed(s) { PRESS } else if hovered(s) { HOVER } else if on { RAISED } else { Color::TRANSPARENT };
        btn(Some(bgc), if on { TEXT } else { TEXT3 }, Some(if on { Color::TRANSPARENT } else { LINE }), R_SM)
    }
}

/// An offline source chip.
pub fn chip_err(_: &Theme, s: button::Status) -> button::Style {
    btn(Some(alpha(RED, if pressed(s) { 0.06 } else if hovered(s) { 0.18 } else { 0.10 })), RED_TEXT, None, R_SM)
}

pub fn link_btn(_: &Theme, s: button::Status) -> button::Style {
    let fg = match s {
        button::Status::Hovered => TEXT,
        button::Status::Pressed => TEXT3,
        _ => TEXT2,
    };
    btn(None, fg, None, R_XS)
}

/// The right-click menu on a download row: a raised card under the pointer.
pub fn menu(_: &Theme) -> container::Style {
    container::Style {
        background: Some(MODAL.into()),
        border: border(LINE, 1.0, R_MD),
        shadow: Shadow { color: alpha(Color::BLACK, 0.5), offset: Vector::new(0.0, 10.0), blur_radius: 28.0 },
        ..Default::default()
    }
}

/// One item in the right-click menu.
pub fn menu_item(_: &Theme, s: button::Status) -> button::Style {
    let bgc = match s {
        button::Status::Pressed => Some(PRESS),
        button::Status::Hovered => Some(HOVER),
        _ => None,
    };
    btn(bgc, TEXT, None, R_SM)
}

/// A small neutral tag beside a row's meta line (its own speed cap).
pub fn tag(_: &Theme) -> container::Style {
    container::Style { background: Some(RAISED.into()), border: border(Color::TRANSPARENT, 0.0, R_XS), ..Default::default() }
}

// ---- inputs, bars, scrollables ------------------------------------------------------

pub fn input(_: &Theme, s: text_input::Status) -> text_input::Style {
    let focused = matches!(s, text_input::Status::Focused { .. });
    let line = match s {
        text_input::Status::Focused { .. } => alpha(ACCENT, 0.6),
        text_input::Status::Hovered => color!(0x333333),
        _ => LINE,
    };
    text_input::Style {
        background: BG.into(),
        border: border(line, if focused { 1.5 } else { 1.0 }, R_MD),
        icon: TEXT2,
        placeholder: TEXT3,
        value: TEXT,
        selection: alpha(ACCENT, 0.35),
    }
}

/// The big search field (same shape as every other input).
pub fn search_input(t: &Theme, s: text_input::Status) -> text_input::Style {
    let mut st = input(t, s);
    st.background = SURFACE.into();
    st
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    /// The download being looked at: the only accent bar on screen.
    Accent,
    /// Other running downloads.
    Active,
    /// Paused, queued, and the disk meter.
    Dim,
    Error,
    Done,
}

pub fn fill_color(fill: Fill) -> Color {
    match fill {
        Fill::Accent => ACCENT,
        Fill::Active => alpha(TEXT2, 0.6),
        Fill::Dim => alpha(TEXT3, 0.5),
        Fill::Error => alpha(RED, 0.7),
        Fill::Done => alpha(GREEN, 0.7),
    }
}

/// A progress bar filled with `c` (`fill_color` for a state).
pub fn bar_of(c: Color) -> impl Fn(&Theme) -> progress_bar::Style {
    move |_| progress_bar::Style { background: TRACK.into(), bar: c.into(), border: border(Color::TRANSPARENT, 0.0, R_PILL) }
}

pub fn scroll(_: &Theme, s: scrollable::Status) -> scrollable::Style {
    let hovered = matches!(s, scrollable::Status::Hovered { is_vertical_scrollbar_hovered: true, .. } | scrollable::Status::Dragged { .. });
    let rail = scrollable::Rail {
        background: None,
        border: border(Color::TRANSPARENT, 0.0, R_PILL),
        scroller: scrollable::Scroller {
            background: (if hovered { color!(0x3a3a3a) } else { color!(0x262626) }).into(),
            border: border(Color::TRANSPARENT, 0.0, R_PILL),
        },
    };
    scrollable::Style {
        container: container::Style::default(),
        vertical_rail: rail,
        horizontal_rail: rail,
        gap: None,
        auto_scroll: scrollable::AutoScroll {
            background: RAISED.into(),
            border: border(LINE, 1.0, R_PILL),
            shadow: Shadow::default(),
            icon: TEXT,
        },
    }
}

pub fn tint(c: Color) -> impl Fn(&Theme, svg::Status) -> svg::Style {
    move |_, _| svg::Style { color: Some(c) }
}
