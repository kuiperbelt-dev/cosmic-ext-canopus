//! Scrolls a section into view in whatever scrolls it, which has no id of its own.

use cosmic::iced::advanced::widget::operation::{Outcome, Scrollable, scrollable::AbsoluteOffset};
use cosmic::iced::advanced::widget::{Id, Operation};
use cosmic::iced::{Point, Rectangle, Vector};

/// First finds the section, then scrolls the scrollable around it. A scrollable is told of after what it holds, so
/// that one is the first after the section that has the section's place in it.
pub struct ShowSection {
    target: Id,
    /// Scrollables passed so far.
    passed: usize,
    /// How many came before the section, and its top left corner.
    found: Option<(usize, Point)>,
}

impl ShowSection {
    pub fn new(target: Id) -> ShowSection {
        ShowSection {
            target,
            passed: 0,
            found: None,
        }
    }
}

impl<T: Send + 'static> Operation<T> for ShowSection {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target) {
            self.found = Some((self.passed, bounds.position()));
        }
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        _content_bounds: Rectangle,
        _translation: Vector,
        _state: &mut dyn Scrollable,
    ) {
        self.passed += 1;
    }

    fn finish(&self) -> Outcome<T> {
        match self.found {
            Some((before, at)) => Outcome::Chain(Box::new(Scroll {
                before,
                at,
                passed: 0,
                done: false,
            })),
            None => Outcome::None,
        }
    }
}

struct Scroll {
    before: usize,
    at: Point,
    passed: usize,
    done: bool,
}

impl<T> Operation<T> for Scroll {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn scrollable(
        &mut self,
        _id: Option<&Id>,
        _bounds: Rectangle,
        content_bounds: Rectangle,
        _translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        self.passed += 1;
        if !self.done && self.passed > self.before && content_bounds.contains(self.at) {
            self.done = true;
            state.scroll_to(AbsoluteOffset {
                x: None,
                y: Some(self.at.y - content_bounds.y),
            });
        }
    }
}
