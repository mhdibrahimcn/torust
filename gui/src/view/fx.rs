//! Small widgets iced has no stock version of: a button that sinks while it
//! is pressed, a row that slides in, and the pointer position for the
//! right-click menu. Each wraps one child and passes everything else on.
use crate::state::Message;
use iced::advanced::layout::{self, Layout};
use iced::advanced::renderer::{self, Quad, Renderer as _};
use iced::advanced::widget::{tree, Operation, Tree, Widget};
use iced::advanced::{mouse, overlay, Clipboard, Shell};
use iced::{touch, Color, Element, Event, Length, Rectangle, Renderer, Size, Theme, Transformation, Vector};

type El<'a> = Element<'a, Message>;

/// A pressed button shrinks this much about its center (and drops half a
/// pixel), on top of its darker Pressed style.
const SINK_SCALE: f32 = 0.96;

#[derive(Debug, Clone, Copy)]
enum Kind {
    Sink,
    /// Drawn `dy` px above its place (clipped to it) under a `cover` (0..1)
    /// of `color`, the list's own background: a fade-in.
    Slide { dy: f32, cover: f32, color: Color },
    /// Publishes `Message::Pointer` on every right press (window
    /// coordinates), before the child sees the press.
    Pointer,
}

struct Fx<'a> {
    content: El<'a>,
    kind: Kind,
}

#[derive(Debug, Default)]
struct FxState {
    pressed: bool,
}

/// Sinks while the left button is held on it.
pub fn sink<'a>(e: impl Into<El<'a>>) -> El<'a> {
    Fx { content: e.into(), kind: Kind::Sink }.into()
}

/// A row on its way in (`motion::slide`).
pub fn slide<'a>(e: impl Into<El<'a>>, dy: f32, cover: f32, color: Color) -> El<'a> {
    Fx { content: e.into(), kind: Kind::Slide { dy, cover, color } }.into()
}

/// Wraps the whole window: right presses report where they happened.
pub fn pointer<'a>(e: impl Into<El<'a>>) -> El<'a> {
    Fx { content: e.into(), kind: Kind::Pointer }.into()
}

impl<'a> From<Fx<'a>> for El<'a> {
    fn from(f: Fx<'a>) -> Self {
        Element::new(f)
    }
}

impl Widget<Message, Theme, Renderer> for Fx<'_> {
    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<FxState>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(FxState::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.content)]
    }

    fn diff(&self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_ref(&self.content));
    }

    fn size(&self) -> Size<Length> {
        self.content.as_widget().size()
    }

    fn size_hint(&self) -> Size<Length> {
        self.content.as_widget().size_hint()
    }

    fn layout(&mut self, tree: &mut Tree, renderer: &Renderer, limits: &layout::Limits) -> layout::Node {
        self.content.as_widget_mut().layout(&mut tree.children[0], renderer, limits)
    }

    fn operate(&mut self, tree: &mut Tree, layout: Layout<'_>, renderer: &Renderer, operation: &mut dyn Operation) {
        self.content.as_widget_mut().operate(&mut tree.children[0], layout, renderer, operation);
    }

    fn update(
        &mut self,
        tree: &mut Tree,
        event: &Event,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        renderer: &Renderer,
        clipboard: &mut dyn Clipboard,
        shell: &mut Shell<'_, Message>,
        viewport: &Rectangle,
    ) {
        match self.kind {
            Kind::Pointer => {
                if let (Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Right)), Some(p)) = (event, cursor.position()) {
                    shell.publish(Message::Pointer(p.x, p.y));
                }
            }
            Kind::Sink => {
                let st = tree.state.downcast_mut::<FxState>();
                let was = st.pressed;
                match event {
                    Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) | Event::Touch(touch::Event::FingerPressed { .. }) => {
                        st.pressed = cursor.is_over(layout.bounds());
                    }
                    Event::Mouse(mouse::Event::ButtonReleased(mouse::Button::Left))
                    | Event::Touch(touch::Event::FingerLifted { .. } | touch::Event::FingerLost { .. }) => st.pressed = false,
                    _ => {}
                }
                if st.pressed != was {
                    shell.request_redraw();
                }
            }
            Kind::Slide { .. } => {}
        }
        self.content.as_widget_mut().update(&mut tree.children[0], event, layout, cursor, renderer, clipboard, shell, viewport);
    }

    fn mouse_interaction(&self, tree: &Tree, layout: Layout<'_>, cursor: mouse::Cursor, viewport: &Rectangle, renderer: &Renderer) -> mouse::Interaction {
        self.content.as_widget().mouse_interaction(&tree.children[0], layout, cursor, viewport, renderer)
    }

    fn draw(
        &self,
        tree: &Tree,
        renderer: &mut Renderer,
        theme: &Theme,
        style: &renderer::Style,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
    ) {
        let child = &tree.children[0];
        let b = layout.bounds();
        let draw = |r: &mut Renderer| self.content.as_widget().draw(child, r, theme, style, layout, cursor, viewport);
        match self.kind {
            Kind::Sink if tree.state.downcast_ref::<FxState>().pressed => {
                let c = b.center();
                let t = Transformation::translate(c.x, c.y + 0.5) * Transformation::scale(SINK_SCALE) * Transformation::translate(-c.x, -c.y);
                renderer.with_transformation(t, draw);
            }
            Kind::Slide { dy, cover, color } if dy > 0.0 || cover > 0.0 => {
                renderer.with_layer(b, |r| {
                    r.with_translation(Vector::new(0.0, -dy), draw);
                    if cover > 0.0 {
                        r.fill_quad(Quad { bounds: b, ..Quad::default() }, Color { a: color.a * cover.min(1.0), ..color });
                    }
                });
            }
            _ => draw(renderer),
        }
    }

    fn overlay<'b>(
        &'b mut self,
        tree: &'b mut Tree,
        layout: Layout<'b>,
        renderer: &Renderer,
        viewport: &Rectangle,
        translation: Vector,
    ) -> Option<overlay::Element<'b, Message, Theme, Renderer>> {
        self.content.as_widget_mut().overlay(&mut tree.children[0], layout, renderer, viewport, translation)
    }
}
