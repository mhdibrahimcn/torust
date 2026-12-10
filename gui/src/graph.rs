//! Canvas pieces iced has no widget for: the speed graph with its area fill,
//! and the dashed outline of the drop zone.
use crate::theme;
use iced::mouse;
use iced::widget::canvas::{self, gradient, path, Frame, Geometry, LineDash, Path, Stroke};
use iced::{Point, Rectangle, Renderer, Size, Theme};

/// Download speed over time: orange line, fading orange area, grid lines.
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
            let fill = gradient::Linear::new(Point::new(0.0, 0.0), Point::new(0.0, h))
                .add_stop(0.0, theme::alpha(theme::ORANGE, 0.34))
                .add_stop(1.0, theme::alpha(theme::ORANGE, 0.0));
            f.fill(&area, fill);
            f.stroke(
                &line,
                Stroke::default().with_color(theme::ORANGE_TEXT).with_width(2.0).with_line_join(canvas::LineJoin::Round),
            );
            let last = pt(n - 1, self.samples[n - 1]);
            f.fill(&Path::circle(last, 4.5), theme::INSPECTOR);
            f.stroke(&Path::circle(last, 4.5), Stroke::default().with_color(theme::ORANGE_TEXT).with_width(2.0));
        }
        vec![f.into_geometry()]
    }
}

/// A rounded dashed outline (iced borders are solid only).
#[derive(Debug, Clone)]
pub struct Dashed {
    pub radius: f32,
    pub color: iced::Color,
}

impl<Message> canvas::Program<Message> for Dashed {
    type State = ();

    fn draw(&self, _: &(), renderer: &Renderer, _: &Theme, bounds: Rectangle, _: mouse::Cursor) -> Vec<Geometry> {
        let mut f = Frame::new(renderer, bounds.size());
        let inset = 1.0;
        let rect = Path::rounded_rectangle(
            Point::new(inset, inset),
            Size::new(bounds.width - inset * 2.0, bounds.height - inset * 2.0),
            self.radius.into(),
        );
        f.fill(&rect, theme::alpha(self.color, 0.05));
        f.stroke(
            &rect,
            Stroke {
                line_dash: LineDash { segments: &[7.0, 6.0], offset: 0 },
                ..Stroke::default().with_color(theme::alpha(self.color, 0.6)).with_width(1.5)
            },
        );
        vec![f.into_geometry()]
    }
}
