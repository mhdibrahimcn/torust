//! Colors, glyphs, source tags, logo and the progress-bar sheen (ports
//! ui/theme.ts, ui/logo.ts, ui/sheen.ts).
use crate::types::CUSTOM_SOURCE_PREFIX;
use ratatui::style::{Color, Modifier, Style};

pub const fn hex(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

pub const ACCENT: Color = hex(0xf74c00); // Rust orange
pub const TEXT: Color = hex(0xf2e8e1);
pub const ALT: Color = hex(0xdea584); // Rust tan
pub const GOOD: Color = hex(0x8fd19e);
pub const WARN: Color = hex(0xf5d76e);
pub const BAD: Color = hex(0xe0475b);
pub const BRIGHT: Color = hex(0xffa066);
pub const RULE: Color = hex(0x6e625b);
pub const PAUSED: Color = hex(0x857a72);

pub mod icon {
    pub const DONE: &str = "✓";
    pub const ERROR: &str = "✗";
    pub const PENDING: &str = "·";
    pub const POINTER: &str = "❯";
    pub const DOT: &str = "·";
    pub const WARN: &str = "⚠";
    pub const BAR: &str = "▌";
    pub const DOWN: &str = "↓";
    pub const UP: &str = "↑";
    pub const PEER: &str = "•";
    pub const PAUSE: &str = "⏸";
}

pub const GUTTER: u16 = 2;

pub fn fg(c: Color) -> Style {
    Style::default().fg(c)
}
pub fn dim() -> Style {
    Style::default().add_modifier(Modifier::DIM)
}
pub fn bold(s: Style) -> Style {
    s.add_modifier(Modifier::BOLD)
}

/// Tag + color for a source id; neutral fallback for unknown/custom ids.
pub fn source_style(id: Option<&str>) -> (String, Color) {
    let known = match id.unwrap_or("") {
        "fitgirl" => Some(("FG", ACCENT)),
        "yts" => Some(("YTS", GOOD)),
        "eztv" => Some(("EZTV", WARN)),
        "nyaa" => Some(("NYAA", BRIGHT)),
        "subsplease" => Some(("SUB", ALT)),
        "tpb-movies" | "tpb-tv" => Some(("TPB", hex(0x5fd0c5))),
        "bittorrented" => Some(("BT", hex(0x7db8f0))),
        _ => None,
    };
    if let Some((t, c)) = known {
        return (t.to_string(), c);
    }
    let own: String = id
        .and_then(|i| i.strip_prefix(CUSTOM_SOURCE_PREFIX))
        .map(|rest| rest.chars().filter(|c| c.is_ascii_alphanumeric()).take(4).collect::<String>().to_uppercase())
        .unwrap_or_default();
    (if own.is_empty() { "•".to_string() } else { own }, ALT)
}

fn rgb(c: Color) -> (f64, f64, f64) {
    match c {
        Color::Rgb(r, g, b) => (r as f64, g as f64, b as f64),
        _ => (255.0, 255.0, 255.0),
    }
}

pub fn lerp(a: Color, b: Color, t: f64) -> Color {
    let (ar, ag, ab) = rgb(a);
    let (br, bg, bb) = rgb(b);
    let c = |x: f64, y: f64| (x + (y - x) * t).round().clamp(0.0, 255.0) as u8;
    Color::Rgb(c(ar, br), c(ag, bg), c(ab, bb))
}

pub const LOGO_LINES: [&str; 3] = [
    "      ✦                 ",
    " ▀█▀ █▀█ █▀█ █ █ █▀▀ ▀█▀",
    "  █  █▄█ █▀▄ █▄█ ▄▄█  █ ",
];
pub const SPROUT: (usize, usize) = (0, 6);

pub fn logo_width() -> u16 {
    LOGO_LINES.iter().map(|l| l.chars().count()).max().unwrap_or(0) as u16
}

/// Per-cell logo color (diagonal sheen), as in components/Logo.tsx.
pub fn logo_color(row: usize, col: usize, line_len: usize) -> Color {
    if (row, col) == SPROUT {
        // Gold spark over the o.
        return hex(0xffd166);
    }
    let rows = LOGO_LINES.len();
    let text_row = row.saturating_sub(1) as f64;
    let text_rows = (rows - 1).max(1) as f64;
    let ty = text_row / ((text_rows - 1.0).max(1.0));
    let last = (line_len.max(2) - 1) as f64;
    let tx = col as f64 / last;
    let t = (tx + ty) / 2.0;
    let (hi, top, base, shade) = (hex(0xffffff), BRIGHT, hex(0xce412b), hex(0x8b2a1a));
    if t < 0.15 {
        lerp(hi, top, t / 0.15)
    } else if t < 0.4 {
        lerp(top, ACCENT, (t - 0.15) / 0.25)
    } else if t < 0.7 {
        lerp(ACCENT, base, (t - 0.4) / 0.3)
    } else {
        lerp(base, shade, (t - 0.7) / 0.3)
    }
}

// --- sheen ---------------------------------------------------------------
pub const SHEEN_PEAK: Color = hex(0xfff1e6);
pub const SHEEN_RADIUS: f64 = 4.5;
pub const SHEEN_GAP: f64 = 8.0;
pub const SHEEN_TICK_MS: u64 = 40;
pub const SHEEN_SPEED: f64 = 0.45;
pub const SHEEN_MAX: f64 = 0.9;

pub fn sheen_period(width: usize) -> f64 {
    (width as f64 + SHEEN_RADIUS * 2.0).ceil() + SHEEN_GAP
}
pub fn sheen_center(tick: u64, period: f64) -> f64 {
    ((tick as f64 * SHEEN_SPEED) % period) - SHEEN_RADIUS
}
pub fn sheen_intensity(i: usize, center: f64) -> f64 {
    let d = (i as f64 - center).abs();
    if d >= SHEEN_RADIUS {
        return 0.0;
    }
    0.5 * (1.0 + (std::f64::consts::PI * d / SHEEN_RADIUS).cos()) * SHEEN_MAX
}

pub const SPINNER: [&str; 10] = ["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn source_tags() {
        assert_eq!(source_style(Some("yts")).0, "YTS");
        assert_eq!(source_style(Some("custom:my-site")).0, "MYSI");
        assert_eq!(source_style(None).0, "•");
        assert_eq!(lerp(hex(0x000000), hex(0xffffff), 0.5), Color::Rgb(128, 128, 128));
    }
}
