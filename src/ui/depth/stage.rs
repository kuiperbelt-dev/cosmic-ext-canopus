//! The widget: the sheets as one picture, with the live list over the front one. While they move, the frames of
//! the film are all there is.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use cosmic::iced::core::image::{FilterMethod, Image, Renderer as _};
use cosmic::iced::core::widget::{Operation, Tree, Widget, tree};
use cosmic::iced::core::{
    Clipboard, Event, Layout, Renderer as _, Shell, Vector, layout, mouse, overlay, renderer,
    window,
};
use cosmic::iced::platform_specific::shell::subsurface_widget::Subsurface;
use cosmic::iced::{Length, Point, Rectangle, Size};
use cosmic::{Element, Renderer, Theme};

use super::DepthMsg;
use super::scene::Scene;
use crate::ui::Message;

/// Who gets the wheel is decided when it starts to turn, and stays so until it rests this long.
const TURN: Duration = Duration::from_millis(300);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Wheel {
    Time,
    List,
}

#[derive(Default)]
struct State {
    turn: Option<(Wheel, Instant)>,
}

struct StageWidget<'a> {
    scene: Rc<RefCell<Scene>>,
    /// The sheet whose list is loaded, or an empty space.
    front: Element<'a, Message>,
    /// The number of that sheet.
    loaded: Option<usize>,
}

/// `front` is the sheet whose list is loaded, with its number.
pub fn stage<'a>(
    scene: Rc<RefCell<Scene>>,
    front: Option<(usize, Element<'a, Message>)>,
) -> Element<'a, Message> {
    let (loaded, front) = front.unzip();
    Element::new(StageWidget {
        scene,
        front: front.unwrap_or_else(|| cosmic::widget::Space::new().into()),
        loaded,
    })
}

impl StageWidget<'_> {
    /// The list can be used: its sheet is in front and nothing moves.
    fn live(&self) -> bool {
        let flight = &self.scene.borrow().flight;
        flight.at_rest() && self.loaded == Some(flight.target())
    }
}

impl Widget<Message, Theme, Renderer> for StageWidget<'_> {
    fn size(&self) -> Size<Length> {
        Size::new(Length::Fill, Length::Fill)
    }

    fn tag(&self) -> tree::Tag {
        tree::Tag::of::<State>()
    }

    fn state(&self) -> tree::State {
        tree::State::new(State::default())
    }

    fn children(&self) -> Vec<Tree> {
        vec![Tree::new(&self.front)]
    }

    fn diff(&mut self, tree: &mut Tree) {
        tree.diff_children(std::slice::from_mut(&mut self.front));
    }

    fn layout(
        &mut self,
        tree: &mut Tree,
        renderer: &Renderer,
        limits: &layout::Limits,
    ) -> layout::Node {
        let size = limits.max();
        let front = {
            let mut scene = self.scene.borrow_mut();
            scene.resize(size);
            scene.stage().front
        };
        let sheet = self
            .front
            .as_widget_mut()
            .layout(
                &mut tree.children[0],
                renderer,
                &layout::Limits::new(Size::ZERO, Size::new(front.width, front.height)),
            )
            .move_to(Point::new(front.x, front.y));
        layout::Node::with_children(size, vec![sheet])
    }

    fn operate(
        &mut self,
        tree: &mut Tree,
        layout: Layout<'_>,
        renderer: &Renderer,
        operation: &mut dyn Operation,
    ) {
        operation.container(None, layout.bounds());
        if self.live() {
            operation.traverse(&mut |operation| {
                self.front.as_widget_mut().operate(
                    &mut tree.children[0],
                    layout.child(0),
                    renderer,
                    operation,
                );
            });
        }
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
        if let Event::Window(window::Event::RedrawRequested(now)) = event {
            let mut scene = self.scene.borrow_mut();
            if let Some(arrived) = scene.tick(*now) {
                shell.publish(Message::Depth(DepthMsg::Arrived(arrived)));
            }
            if !scene.flight.still() {
                shell.request_redraw();
            } else if let Some(at) = scene.settle_at {
                shell.request_redraw_at(at);
            }
        }
        let now = Instant::now();
        let wheel = match event {
            Event::Mouse(mouse::Event::WheelScrolled { delta })
                if cursor.is_over(layout.bounds()) =>
            {
                Some(*delta)
            }
            _ => None,
        };
        let state = tree.state.downcast_mut::<State>();
        let turn = state
            .turn
            .filter(|(_, last)| now.duration_since(*last) < TURN)
            .map(|(whose, _)| whose);
        if self.live() && (wheel.is_none() || turn != Some(Wheel::Time)) {
            self.front.as_widget_mut().update(
                &mut tree.children[0],
                event,
                layout.child(0),
                cursor,
                renderer,
                clipboard,
                shell,
                viewport,
            );
        }
        if let Some(delta) = wheel {
            let state = tree.state.downcast_mut::<State>();
            if shell.is_event_captured() || turn == Some(Wheel::List) {
                state.turn = Some((Wheel::List, now));
                shell.capture_event();
                return;
            }
            state.turn = Some((Wheel::Time, now));
            {
                let mut scene = self.scene.borrow_mut();
                match delta {
                    mouse::ScrollDelta::Lines { y, .. } => scene.wheel(y),
                    mouse::ScrollDelta::Pixels { y, .. } => scene.drag(y, now),
                }
            }
            shell.publish(Message::Depth(DepthMsg::Moved));
            shell.capture_event();
            shell.request_redraw();
            return;
        }
        if shell.is_event_captured() {
            return;
        }
        if let Event::Mouse(mouse::Event::ButtonPressed(mouse::Button::Left)) = event
            && let Some(at) = cursor.position_in(layout.bounds())
        {
            let scene = self.scene.borrow();
            if let Some(n) = scene.at(at)
                && n != scene.flight.target()
            {
                shell.publish(Message::Depth(DepthMsg::To(n)));
                shell.capture_event();
            }
        }
    }

    fn mouse_interaction(
        &self,
        tree: &Tree,
        layout: Layout<'_>,
        cursor: mouse::Cursor,
        viewport: &Rectangle,
        renderer: &Renderer,
    ) -> mouse::Interaction {
        if self.live() {
            let of_list = self.front.as_widget().mouse_interaction(
                &tree.children[0],
                layout.child(0),
                cursor,
                viewport,
                renderer,
            );
            if of_list != mouse::Interaction::None {
                return of_list;
            }
        }
        let scene = self.scene.borrow();
        let on = cursor
            .position_in(layout.bounds())
            .and_then(|p| scene.at(p))
            .is_some_and(|n| n != scene.flight.target());
        if on {
            mouse::Interaction::Pointer
        } else {
            mouse::Interaction::None
        }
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
        let bounds = layout.bounds();
        let scale = style.scale_factor as f32;
        let mut scene = self.scene.borrow_mut();
        if !scene.flight.still()
            && let Some(film) = scene.moving(theme, scale)
        {
            // The window has nothing here meanwhile, so nothing of it has to be drawn again.
            Widget::<Message, Theme, Renderer>::draw(
                &Subsurface::new(film),
                &Tree::empty(),
                renderer,
                theme,
                style,
                layout,
                cursor,
                viewport,
            );
            return;
        }
        let handle = scene.still(theme, scale);
        drop(scene);
        renderer.draw_image(
            Image::new(handle)
                .filter_method(FilterMethod::Nearest)
                .snap(true),
            bounds,
            bounds,
        );
        if self.live() {
            // In a layer, images lie over everything else.
            renderer.with_layer(bounds, |renderer| {
                self.front.as_widget().draw(
                    &tree.children[0],
                    renderer,
                    theme,
                    style,
                    layout.child(0),
                    cursor,
                    viewport,
                );
            });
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
        if !self.live() {
            return None;
        }
        self.front.as_widget_mut().overlay(
            &mut tree.children[0],
            layout.child(0),
            renderer,
            viewport,
            translation,
        )
    }

    fn a11y_nodes(
        &self,
        layout: Layout<'_>,
        tree: &Tree,
        cursor: mouse::Cursor,
    ) -> iced_accessibility::A11yTree {
        if self.live() {
            let list = self.front.as_widget();
            list.a11y_nodes(layout.child(0), &tree.children[0], cursor)
        } else {
            iced_accessibility::A11yTree::default()
        }
    }
}
