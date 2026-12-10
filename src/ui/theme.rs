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

// --- color depth -------------------------------------------------------------

/// True when the terminal understands 24-bit `38;2;r;g;b` colors.
/// macOS Terminal.app (before macOS 26) does not: it reads the r/g/b numbers
/// as separate SGR codes, so a channel of 8 hides text and 7 reverses it.
/// `TORUST_COLOR=truecolor|256` overrides the guess.
pub fn truecolor() -> bool {
    static TC: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *TC.get_or_init(|| {
        let var = |k: &str| std::env::var(k).unwrap_or_default().to_lowercase();
        detect_truecolor(&var("TORUST_COLOR"), &var("COLORTERM"), &var("TERM_PROGRAM"), &var("TERM"))
    })
}

pub fn detect_truecolor(force: &str, colorterm: &str, term_program: &str, term: &str) -> bool {
    match force {
        "truecolor" | "24bit" | "rgb" => return true,
        "256" | "ansi" | "8bit" => return false,
        _ => {}
    }
    if colorterm == "truecolor" || colorterm == "24bit" {
        return true;
    }
    if term_program == "apple_terminal" {
        return false;
    }
    if term.contains("direct") || term.contains("truecolor") {
        return true;
    }
    matches!(
        term_program,
        "iterm.app" | "wezterm" | "ghostty" | "vscode" | "hyper" | "tabby" | "warpterminal" | "rio" | "alacritty" | "kitty"
    ) || term.contains("kitty") || term.contains("alacritty") || term.contains("ghostty")
}

/// Nearest xterm-256 palette index for an RGB color.
pub fn to_256(r: u8, g: u8, b: u8) -> u8 {
    const LV: [u8; 6] = [0, 95, 135, 175, 215, 255];
    let near = |v: u8| -> usize {
        (0..6).min_by_key(|&i| (LV[i] as i32 - v as i32).abs()).unwrap()
    };
    let (ri, gi, bi) = (near(r), near(g), near(b));
    let cube = (16 + 36 * ri + 6 * gi + bi) as u8;
    let d = |a: (i32, i32, i32)| {
        let (x, y, z) = (a.0 - r as i32, a.1 - g as i32, a.2 - b as i32);
        x * x + y * y + z * z
    };
    let cube_d = d((LV[ri] as i32, LV[gi] as i32, LV[bi] as i32));
    let avg = (r as i32 + g as i32 + b as i32) / 3;
    let gi2 = ((avg - 8).max(0) / 10).min(23);
    let gv = 8 + 10 * gi2;
    if d((gv, gv, gv)) < cube_d { (232 + gi2) as u8 } else { cube }
}

/// Rewrite every RGB cell color to the 256-color palette (no-op on truecolor terminals).
pub fn fit_colors(buf: &mut ratatui::buffer::Buffer) {
    if truecolor() {
        return;
    }
    downgrade(buf);
}

pub fn downgrade(buf: &mut ratatui::buffer::Buffer) {
    let map = |c: Color| match c {
        Color::Rgb(r, g, b) => Color::Indexed(to_256(r, g, b)),
        other => other,
    };
    for cell in buf.content.iter_mut() {
        cell.fg = map(cell.fg);
        cell.bg = map(cell.bg);
        cell.underline_color = map(cell.underline_color);
    }
}

#[cfg(test)]
mod color_tests {
    use super::*;
    #[test]
    fn detects_terminals() {
        assert!(!detect_truecolor("", "", "apple_terminal", "xterm-256color"));
        assert!(detect_truecolor("", "truecolor", "apple_terminal", "xterm-256color"));
        assert!(detect_truecolor("", "", "iterm.app", "xterm-256color"));
        assert!(!detect_truecolor("256", "truecolor", "", ""));
        assert!(detect_truecolor("truecolor", "", "apple_terminal", ""));
        assert!(!detect_truecolor("", "", "", "xterm-256color"));
    }
    #[test]
    fn maps_to_palette() {
        assert_eq!(to_256(0, 0, 0), 16);
        assert_eq!(to_256(255, 255, 255), 231);
        assert_eq!(to_256(0xf7, 0x4c, 0x00), 202); // rust orange
        assert!((232..=255).contains(&to_256(0x30, 0x30, 0x30)));
        let mut b = ratatui::buffer::Buffer::empty(ratatui::layout::Rect::new(0, 0, 2, 1));
        b.content[0].fg = Color::Rgb(0xf7, 0x4c, 0x00);
        downgrade(&mut b);
        assert_eq!(b.content[0].fg, Color::Indexed(202));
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
