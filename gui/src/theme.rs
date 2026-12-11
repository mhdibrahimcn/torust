//! Colors, fonts and per-widget style functions. Every color lives here.
//!
//! Neutral grey grounds, tonal elevation (lighter grey = higher), Rust orange
//! only as an accent. Shapes follow Material 3 Expressive: pill buttons and
//! chips, 22px cards, 15px inputs, thick fully-rounded progress bars.
use iced::border::{Border, Radius};
use iced::font::{Family, Weight};
use iced::widget::{button, container, progress_bar, scrollable, svg, text_input};
use iced::{color, Background, Color, Font, Shadow, Theme, Vector};

pub const BG: Color = color!(0x1c1c1e);
pub const SIDE: Color = color!(0x1f1f22);
pub const SURFACE: Color = color!(0x26262a);
pub const RAISED: Color = color!(0x2f2f34);
pub const HOVER: Color = color!(0x34343a);
pub const INSPECTOR: Color = color!(0x222225);
pub const LINE: Color = color!(0x3a3a40);
pub const LINE_SOFT: Color = color!(0x2e2e33);
pub const TRACK: Color = color!(0x37373d);
/// Placeholder rows while a list loads.
pub const SKELETON_BAR: Color = color!(0x323238);

pub const TEXT: Color = color!(0xececef);
pub const TEXT2: Color = color!(0xa1a1aa);
pub const TEXT3: Color = color!(0x6e6e76);

pub const ORANGE: Color = color!(0xf74c00);
/// Orange for small text (passes contrast on the grey grounds).
pub const ORANGE_TEXT: Color = color!(0xff6a2e);
pub const TAN: Color = color!(0xdea584);
pub const GOLD: Color = color!(0xffd166);
pub const RED: Color = color!(0xe5484d);
pub const RED_TEXT: Color = color!(0xff7b7f);
pub const PAUSED_FILL: Color = color!(0x8a7566);

pub const R_CARD: f32 = 22.0;
pub const R_INPUT: f32 = 15.0;
pub const R_PILL: f32 = 999.0;
pub const R_TILE: f32 = 14.0;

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
        iced::theme::Palette { background: BG, text: TEXT, primary: ORANGE, success: GOLD, warning: TAN, danger: RED },
    )
}

pub fn alpha(c: Color, a: f32) -> Color {
    Color { a, ..c }
}

pub fn mix(a: Color, b: Color, t: f32) -> Color {
    Color { r: a.r + (b.r - a.r) * t, g: a.g + (b.g - a.g) * t, b: a.b + (b.b - a.b) * t, a: a.a + (b.a - a.a) * t }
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
    container::Style {
        background: Some(SIDE.into()),
        border: Border { color: LINE_SOFT, width: 0.0, radius: 0.0.into() },
        ..Default::default()
    }
}

/// Settings' save bar, pinned under the scrolling page.
pub fn save_bar(_: &Theme) -> container::Style {
    container::Style {
        background: Some(BG.into()),
        border: Border { color: LINE_SOFT, width: 1.0, radius: 0.0.into() },
        ..Default::default()
    }
}

/// The picker's loading sweep track.
pub fn inspector(_: &Theme) -> container::Style {
    container::Style { background: Some(INSPECTOR.into()), ..Default::default() }
}

pub fn card(_: &Theme) -> container::Style {
    container::Style {
        background: Some(SURFACE.into()),
        border: border(LINE_SOFT, 1.0, R_CARD),
        ..Default::default()
    }
}

pub fn card_r(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(SURFACE.into()),
        border: border(LINE_SOFT, 1.0, radius),
        ..Default::default()
    }
}

pub fn raised_box(radius: f32) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(RAISED.into()), border: border(LINE_SOFT, 1.0, radius), ..Default::default() }
}

pub fn tile(tint: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(alpha(tint, 0.10).into()),
        border: border(alpha(tint, 0.18), 1.0, R_TILE),
        ..Default::default()
    }
}

pub fn chip(fg: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(alpha(fg, 0.14).into()),
        text_color: Some(fg),
        border: border(Color::TRANSPARENT, 0.0, R_PILL),
        ..Default::default()
    }
}

pub fn outline_chip(fg: Color, bgc: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(bgc.into()),
        text_color: Some(fg),
        border: border(alpha(fg, 0.45), 1.0, R_PILL),
        ..Default::default()
    }
}

pub fn pill_box(_: &Theme) -> container::Style {
    container::Style { background: Some(SIDE.into()), border: border(LINE_SOFT, 1.0, R_PILL), ..Default::default() }
}

pub fn batch_tray(_: &Theme) -> container::Style {
    container::Style {
        background: Some(RAISED.into()),
        border: border(alpha(ORANGE, 0.45), 1.0, R_CARD),
        shadow: Shadow { color: alpha(Color::BLACK, 0.35), offset: Vector::new(0.0, 6.0), blur_radius: 18.0 },
        ..Default::default()
    }
}

pub fn modal(_: &Theme) -> container::Style {
    container::Style {
        background: Some(RAISED.into()),
        border: border(LINE, 1.0, 28.0),
        shadow: Shadow { color: alpha(Color::BLACK, 0.5), offset: Vector::new(0.0, 12.0), blur_radius: 32.0 },
        ..Default::default()
    }
}

pub fn scrim(_: &Theme) -> container::Style {
    container::Style { background: Some(alpha(Color::BLACK, 0.55).into()), ..Default::default() }
}

pub fn toast(error: bool) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style {
        background: Some(color!(0x3a3a40).into()),
        text_color: Some(TEXT),
        border: border(if error { alpha(RED, 0.6) } else { LINE }, 1.0, R_PILL),
        shadow: Shadow { color: alpha(Color::BLACK, 0.4), offset: Vector::new(0.0, 8.0), blur_radius: 24.0 },
        ..Default::default()
    }
}

pub fn drop_overlay(_: &Theme) -> container::Style {
    container::Style { background: Some(alpha(BG, 0.86).into()), ..Default::default() }
}

pub fn hairline(_: &Theme) -> container::Style {
    container::Style { background: Some(LINE_SOFT.into()), ..Default::default() }
}

/// An empty checkbox outline in a placeholder row.
pub fn skeleton_box(_: &Theme) -> container::Style {
    container::Style { border: border(color!(0x3a3a41), 1.5, 6.0), ..Default::default() }
}

pub fn dot(c: Color) -> impl Fn(&Theme) -> container::Style {
    move |_| container::Style { background: Some(c.into()), border: border(Color::TRANSPARENT, 0.0, R_PILL), ..Default::default() }
}

pub fn kbd(_: &Theme) -> container::Style {
    container::Style { border: border(LINE, 1.0, 6.0), text_color: Some(TEXT2), ..Default::default() }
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

/// Filled orange pill: the one primary action per surface.
pub fn primary(_: &Theme, s: button::Status) -> button::Style {
    let c = match s {
        button::Status::Hovered => color!(0xff5f14),
        button::Status::Pressed => color!(0xd94300),
        button::Status::Disabled => alpha(ORANGE, 0.35),
        button::Status::Active => ORANGE,
    };
    btn(Some(c), Color::WHITE, None, R_PILL)
}

/// The "Add torrent" header button: a primary pill, tonal hover step, no shadow.
pub fn fab(t: &Theme, s: button::Status) -> button::Style {
    let mut st = primary(t, s);
    st.border.radius = Radius::from(R_PILL);
    st.shadow = Shadow::default();
    st
}

/// Tonal grey pill.
pub fn tonal(_: &Theme, s: button::Status) -> button::Style {
    let c = match s {
        button::Status::Hovered => HOVER,
        button::Status::Pressed => LINE,
        _ => RAISED,
    };
    let fg = if s == button::Status::Disabled { TEXT3 } else { TEXT };
    btn(Some(c), fg, Some(LINE_SOFT), R_PILL)
}

pub fn ghost(_: &Theme, s: button::Status) -> button::Style {
    match s {
        button::Status::Hovered | button::Status::Pressed => btn(Some(RAISED), TEXT, None, R_PILL),
        _ => btn(None, TEXT2, None, R_PILL),
    }
}

pub fn danger(_: &Theme, s: button::Status) -> button::Style {
    let c = match s {
        button::Status::Hovered => color!(0xf05a5f),
        button::Status::Pressed => color!(0xc93b40),
        _ => RED,
    };
    btn(Some(c), Color::WHITE, None, R_PILL)
}

/// Round icon button; `accent` tints it orange on hover (download).
pub fn icon_btn(accent: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| match (s, accent) {
        (button::Status::Hovered | button::Status::Pressed, true) => btn(Some(ORANGE), Color::WHITE, None, R_PILL),
        (button::Status::Hovered | button::Status::Pressed, false) => btn(Some(HOVER), TEXT, Some(LINE), R_PILL),
        _ => btn(Some(RAISED), TEXT2, Some(LINE_SOFT), R_PILL),
    }
}

pub fn nav(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        if active {
            btn(Some(alpha(ORANGE, 0.16)), TEXT, None, R_PILL)
        } else if matches!(s, button::Status::Hovered | button::Status::Pressed) {
            btn(Some(RAISED), TEXT, None, R_PILL)
        } else {
            btn(None, TEXT2, None, R_PILL)
        }
    }
}

/// Segment inside a segmented pill control.
pub fn segment(active: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        if active {
            let mut st = btn(Some(RAISED), TEXT, Some(LINE), R_PILL);
            st.shadow = Shadow { color: alpha(Color::BLACK, 0.25), offset: Vector::new(0.0, 1.0), blur_radius: 3.0 };
            st
        } else if matches!(s, button::Status::Hovered | button::Status::Pressed) {
            btn(Some(alpha(RAISED, 0.6)), TEXT, None, R_PILL)
        } else {
            btn(None, TEXT2, None, R_PILL)
        }
    }
}

/// A download card. Hover lifts it one tonal step; selection gets an orange edge.
pub fn card_btn(selected: bool, error: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        let hovered = matches!(s, button::Status::Hovered | button::Status::Pressed);
        let base = if error { mix(SURFACE, RED, 0.06) } else { SURFACE };
        let bgc = if selected {
            mix(SURFACE, RAISED, 0.7)
        } else if hovered {
            mix(base, RAISED, 0.8)
        } else {
            base
        };
        let line = if selected {
            ORANGE
        } else if error {
            alpha(RED, 0.45)
        } else {
            LINE_SOFT
        };
        let mut st = btn(Some(bgc), TEXT, Some(line), R_CARD);
        if selected {
            st.border.width = 1.5;
        }
        st
    }
}

/// A search-result row (flat, tinted when marked or hovered).
pub fn row_btn(marked: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        let hovered = matches!(s, button::Status::Hovered | button::Status::Pressed);
        let bgc = match (marked, hovered) {
            (true, _) => Some(alpha(ORANGE, if hovered { 0.12 } else { 0.08 })),
            (false, true) => Some(RAISED),
            _ => None,
        };
        btn(bgc, TEXT, None, 16.0)
    }
}

/// A file / folder row in the picker's tree.
pub fn tree_row(_: &Theme, s: button::Status) -> button::Style {
    let hovered = matches!(s, button::Status::Hovered | button::Status::Pressed);
    btn(hovered.then_some(RAISED), TEXT, None, 10.0)
}

pub fn chip_btn(fg: Color, on: bool) -> impl Fn(&Theme, button::Status) -> button::Style {
    move |_, s| {
        let hovered = matches!(s, button::Status::Hovered | button::Status::Pressed);
        let bgc = if hovered { RAISED } else { SURFACE };
        let mut st = btn(Some(bgc), fg, Some(LINE_SOFT), R_PILL);
        if !on {
            st.background = Some(Background::Color(alpha(SURFACE, 0.4)));
            st.text_color = TEXT3;
        }
        st
    }
}

pub fn link_btn(_: &Theme, s: button::Status) -> button::Style {
    let fg = if matches!(s, button::Status::Hovered) { TEXT } else { TEXT2 };
    btn(None, fg, None, 6.0)
}

// ---- inputs, bars, scrollables ------------------------------------------------------

pub fn input(_: &Theme, s: text_input::Status) -> text_input::Style {
    let line = match s {
        text_input::Status::Focused { .. } => ORANGE,
        text_input::Status::Hovered => color!(0x4a4a52),
        _ => LINE,
    };
    let width = if matches!(s, text_input::Status::Focused { .. }) { 2.0 } else { 1.0 };
    text_input::Style {
        background: SURFACE.into(),
        border: border(line, width, R_INPUT),
        icon: TEXT2,
        placeholder: TEXT3,
        value: TEXT,
        selection: alpha(ORANGE, 0.35),
    }
}

/// The big search field: orange focus ring, slightly taller radius.
pub fn search_input(t: &Theme, s: text_input::Status) -> text_input::Style {
    let mut st = input(t, s);
    st.border.radius = Radius::from(18.0);
    st
}

/// Inline input sitting inside a tinted tile (magnet field).
pub fn inset_input(_: &Theme, s: text_input::Status) -> text_input::Style {
    let line = if matches!(s, text_input::Status::Focused { .. }) { ORANGE } else { LINE };
    text_input::Style {
        background: BG.into(),
        border: border(line, 1.0, R_PILL),
        icon: TEXT2,
        placeholder: TEXT3,
        value: TEXT,
        selection: alpha(ORANGE, 0.35),
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Fill {
    Download,
    Paused,
    Error,
    Done,
    Queued,
}

pub fn fill_background(fill: Fill) -> Background {
    match fill {
        Fill::Download => {
            // Orange ember fading toward gold at the leading edge.
            let g = iced::gradient::Linear::new(iced::Radians(std::f32::consts::FRAC_PI_2))
                .add_stop(0.0, ORANGE)
                .add_stop(0.75, color!(0xff7a1a))
                .add_stop(1.0, color!(0xffa64d));
            Background::Gradient(g.into())
        }
        Fill::Paused => PAUSED_FILL.into(),
        Fill::Error => RED.into(),
        Fill::Done => GOLD.into(),
        Fill::Queued => TEXT3.into(),
    }
}

pub fn bar(fill: Fill) -> impl Fn(&Theme) -> progress_bar::Style {
    move |_| progress_bar::Style {
        background: TRACK.into(),
        bar: fill_background(fill),
        border: border(Color::TRANSPARENT, 0.0, R_PILL),
    }
}

pub fn scroll(_: &Theme, s: scrollable::Status) -> scrollable::Style {
    let hovered = matches!(s, scrollable::Status::Hovered { is_vertical_scrollbar_hovered: true, .. } | scrollable::Status::Dragged { .. });
    let rail = scrollable::Rail {
        background: None,
        border: border(Color::TRANSPARENT, 0.0, R_PILL),
        scroller: scrollable::Scroller {
            background: (if hovered { color!(0x55555c) } else { color!(0x3f3f45) }).into(),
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
