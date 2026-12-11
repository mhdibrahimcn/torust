//! Canvas pieces iced has no widget for: the speed graph, a small loading
//! spinner, progress bars with motion, loading placeholders, the
//! "connecting" network glyph and the finish check.
use crate::motion;
use crate::theme;
use iced::mouse;
use iced::widget::canvas::{self, gradient, path, Frame, Geometry, Path, Stroke};
use iced::{Color, Point, Radians, Rectangle, Renderer, Size, Theme};

/// Download speed over time: a thin accent line over a flat 10% fill and
/// hairline grid.
#[derive(Debug, Clone)]
pub struct SpeedGraph {
    pub samples: Vec<f32>,
    /// How many samples the x axis spans (the chosen range).
    pub span: usize,
}

impl SpeedGraph {
    pub fn max(&self) -> f32 {
        self.samples.iter().copied().fold(0.0, f32::max)
    }
}

impl<Message> canvas::Program<Message> for SpeedGraph {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        let top = 6.0;
        for i in 0..3 {
            let y = top + (h - top) * i as f32 / 3.0;
            f.stroke(&Path::line(Point::new(0.0, y), Point::new(w, y)), Stroke::default().with_color(theme::LINE_SOFT).with_width(1.0));
        }
        let n = self.samples.len();
        if n >= 2 {
            let max = self.max().max(1.0) * 1.15;
            let span = self.span.max(n).max(2) as f32 - 1.0;
            let x0 = w - (n as f32 - 1.0) / span * w;
            let pt = |i: usize, v: f32| Point::new(x0 + i as f32 / span * w, h - 2.0 - (v / max) * (h - top - 2.0));
            let line = Path::new(|b: &mut path::Builder| {
                b.move_to(pt(0, self.samples[0]));
                for (i, v) in self.samples.iter().enumerate().skip(1) {
                    b.line_to(pt(i, *v));
                }
            });
            let area = Path::new(|b: &mut path::Builder| {
                b.move_to(Point::new(x0, h));
                for (i, v) in self.samples.iter().enumerate() {
                    b.line_to(pt(i, *v));
                }
                b.line_to(Point::new(w, h));
                b.close();
            });
            f.fill(&area, theme::alpha(theme::ACCENT, 0.10));
            f.stroke(
                &line,
                Stroke::default().with_color(theme::ACCENT).with_width(1.5).with_line_join(canvas::LineJoin::Round),
            );
        }
        vec![f.into_geometry()]
    }
}

/// A plain circular spinner: a faint ring with a quarter arc in `color`,
/// turned by `phase` (0..1, one full turn).
#[derive(Debug, Clone)]
pub struct Spinner {
    pub phase: f32,
    pub color: iced::Color,
    pub width: f32,
}

impl<Message> canvas::Program<Message> for Spinner {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let center = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let radius = (bounds.width.min(bounds.height) - self.width) / 2.0;
        if radius > 0.0 {
            let stroke = |c| Stroke::default().with_color(c).with_width(self.width).with_line_cap(canvas::LineCap::Round);
            f.stroke(&Path::circle(center, radius), stroke(theme::alpha(theme::TEXT3, 0.35)));
            let start = self.phase.rem_euclid(1.0) * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            let arc = Path::new(|b: &mut path::Builder| {
                b.arc(path::Arc { center, radius, start_angle: Radians(start), end_angle: Radians(start + std::f32::consts::FRAC_PI_2) });
            });
            f.stroke(&arc, stroke(self.color));
        }
        vec![f.into_geometry()]
    }
}

/// A pill from `x0` to `x1` (radius clamped to fit).
fn pill(x0: f32, x1: f32, h: f32) -> Path {
    let w = (x1 - x0).max(0.0);
    Path::rounded_rectangle(Point::new(x0, 0.0), Size::new(w, h), (h / 2.0).min(w / 2.0).into())
}

/// A soft band from `x` to `x + w`: transparent, `c` in the middle, transparent.
fn band(x: f32, w: f32, c: Color) -> gradient::Linear {
    gradient::Linear::new(Point::new(x, 0.0), Point::new(x + w.max(0.01), 0.0))
        .add_stop(0.0, Color { a: 0.0, ..c })
        .add_stop(0.5, c)
        .add_stop(1.0, Color { a: 0.0, ..c })
}

/// A progress bar (track and fill) with the motion on top: a glint along
/// the fill while it downloads, an orange blob searching the empty part
/// while it connects, a shine across it while it starts.
#[derive(Debug, Clone, Copy)]
pub struct Bar {
    pub value: f32,
    pub fill: Color,
    /// The glint's sweep position (0..1).
    pub glint: Option<f32>,
    /// The searching blob's position (0..1).
    pub sweep: Option<f32>,
    /// The placeholder shine's position (0..1); no fill is drawn.
    pub shimmer: Option<f32>,
}

impl<Message> canvas::Program<Message> for Bar {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        f.fill(&pill(0.0, w, h), theme::TRACK);
        if let Some(p) = self.shimmer {
            shine(&mut f, 0.0, w, h, p);
            return vec![f.into_geometry()];
        }
        let fw = self.value.clamp(0.0, 1.0) * w;
        if fw > 0.0 {
            f.fill(&pill(0.0, fw, h), self.fill);
        }
        if let Some(p) = self.glint.filter(|_| fw > 4.0) {
            let x = motion::glint_x(p, fw);
            let (a, b) = (x.max(0.0), (x + motion::GLINT_W).min(fw));
            if b > a {
                f.fill(&pill(a, b, h), band(x, motion::GLINT_W, Color::from_rgba(1.0, 1.0, 1.0, 0.75)));
            }
        }
        if let Some(p) = self.sweep {
            let empty = w - fw;
            if empty > 4.0 {
                let bw = (empty * 0.3).max(24.0);
                let x = fw - bw + p * (empty + bw);
                let (a, b) = (x.max(fw), (x + bw).min(w));
                if b > a {
                    f.fill(&pill(a, b, h), band(x, bw, theme::alpha(theme::ACCENT, 0.85)));
                }
            }
        }
        vec![f.into_geometry()]
    }
}

/// The loading shine over `x0..x1`: a lighter band, about as wide as the
/// span, that crosses it from left to right.
fn shine(f: &mut Frame, x0: f32, x1: f32, h: f32, p: f32) {
    let w = x1 - x0;
    let bw = w * 0.9;
    let x = x0 - 0.5 * w - bw / 2.0 + p * 2.0 * w;
    let (a, b) = (x.max(x0), (x + bw).min(x1));
    if b > a {
        f.fill(&pill(a, b, h), band(x, bw, theme::SKELETON_SHINE));
    }
}

/// A grey placeholder bar for content that is loading, with the shine
/// (`phase` None: still).
#[derive(Debug, Clone, Copy)]
pub struct Skeleton {
    pub phase: Option<f32>,
}

impl<Message> canvas::Program<Message> for Skeleton {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let (w, h) = (bounds.width, bounds.height);
        f.fill(&pill(0.0, w, h), theme::SKELETON_BAR);
        if let Some(p) = self.phase {
            shine(&mut f, 0.0, w, h, p);
        }
        vec![f.into_geometry()]
    }
}

/// Spokes in the "connecting" glyph (a small version of the logo's network).
pub const SPOKES: usize = 8;

/// The logo's network while a download connects: the center beats, and
/// each connected peer lights one spoke and its end node.
#[derive(Debug, Clone, Copy)]
pub struct Network {
    /// Lit spokes (connected peers, at most `SPOKES`).
    pub lit: usize,
    /// The center's scale (`motion::beat`).
    pub beat: f32,
}

/// The order spokes light in: spread around the circle, not clockwise.
const SPOKE_ORDER: [usize; SPOKES] = [0, 4, 2, 6, 1, 5, 3, 7];

impl<Message> canvas::Program<Message> for Network {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let s = bounds.width.min(bounds.height) / 34.0;
        let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
        let (off, node_off) = (theme::SPOKE_OFF, theme::NODE_OFF);
        for (n, i) in SPOKE_ORDER.iter().enumerate() {
            let on = n < self.lit;
            let a = *i as f32 / SPOKES as f32 * std::f32::consts::TAU - std::f32::consts::FRAC_PI_2;
            let end = Point::new(c.x + 13.0 * s * a.cos(), c.y + 13.0 * s * a.sin());
            f.stroke(&Path::line(c, end), Stroke::default().with_color(if on { theme::ACCENT } else { off }).with_width(1.5 * s));
            f.fill(&Path::circle(end, 2.6 * s), if on { theme::ACCENT } else { node_off });
        }
        f.fill(&Path::circle(c, 4.2 * s * self.beat), theme::ACCENT);
        vec![f.into_geometry()]
    }
}

/// The finish check: a green disc with a dark tick, at `scale` (the pop).
#[derive(Debug, Clone, Copy)]
pub struct Check {
    pub scale: f32,
}

impl<Message> canvas::Program<Message> for Check {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let s = self.scale.max(0.0);
        if s > 0.01 {
            let d = bounds.width.min(bounds.height);
            let c = Point::new(bounds.width / 2.0, bounds.height / 2.0);
            // the overshoot may pass the bounds a little: keep it inside
            let r = (d / 2.0 / 1.12) * s;
            f.fill(&Path::circle(c, r), theme::GREEN);
            let p = |x: f32, y: f32| Point::new(c.x + x * r, c.y + y * r);
            let tick = Path::new(|b| {
                b.move_to(p(-0.45, 0.02));
                b.line_to(p(-0.12, 0.34));
                b.line_to(p(0.46, -0.3));
            });
            f.stroke(
                &tick,
                Stroke::default()
                    .with_color(theme::BG)
                    .with_width((r * 0.28).max(1.0))
                    .with_line_cap(canvas::LineCap::Round)
                    .with_line_join(canvas::LineJoin::Round),
            );
        }
        vec![f.into_geometry()]
    }
}
