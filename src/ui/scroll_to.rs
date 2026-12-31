//! Scrolls a section into view in whatever scrolls it, which has no id of its own.

use cosmic::iced::advanced::widget::operation::{Outcome, Scrollable, scrollable::AbsoluteOffset};
use cosmic::iced::advanced::widget::{Id, Operation};
use cosmic::iced::{Length, Rectangle, Vector};
use cosmic::{Element, widget};

/// A row of a list, which can be scrolled to while it is `marked`: the keyboard is on it.
pub fn marked_row<'a, M: 'a>(row: impl Into<Element<'a, M>>, marked: bool) -> Element<'a, M> {
    let row = widget::container(row).width(Length::Fill);
    if marked { row.id(marked_id()) } else { row }.into()
}

fn marked_id() -> Id {
    Id::new("marked-row")
}

/// First finds the section, then scrolls the scrollable around it. A scrollable is told of after what it holds, so
/// that one is the first after the section that has the section's place in it.
pub struct ShowSection {
    target: Id,
    /// Scrolls no further than it takes to see all of it. Otherwise it goes to the top.
    least: bool,
    /// Scrollables passed so far.
    passed: usize,
    /// How many came before the section, and its place.
    found: Option<(usize, Rectangle)>,
}

impl ShowSection {
    pub fn new(target: Id) -> ShowSection {
        ShowSection {
            target,
            least: false,
            passed: 0,
            found: None,
        }
    }

    /// The marked row, wherever it is.
    pub fn marked() -> ShowSection {
        ShowSection {
            least: true,
            ..ShowSection::new(marked_id())
        }
    }
}

impl<T: Send + 'static> Operation<T> for ShowSection {
    fn traverse(&mut self, operate: &mut dyn FnMut(&mut dyn Operation<T>)) {
        operate(self);
    }

    fn container(&mut self, id: Option<&Id>, bounds: Rectangle) {
        if id == Some(&self.target) {
            self.found = Some((self.passed, bounds));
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
                least: self.least,
                passed: 0,
                done: false,
            })),
            None => Outcome::None,
        }
    }
}

struct Scroll {
    before: usize,
    at: Rectangle,
    least: bool,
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
        bounds: Rectangle,
        content_bounds: Rectangle,
        translation: Vector,
        state: &mut dyn Scrollable,
    ) {
        self.passed += 1;
        if !self.done && self.passed > self.before && content_bounds.contains(self.at.position()) {
            self.done = true;
            let top = self.at.y - content_bounds.y;
            let bottom = top + self.at.height - bounds.height;
            let y = match self.least {
                true if top < translation.y => top,
                true if bottom > translation.y => bottom,
                true => return,
                false => top,
            };
            state.scroll_to(AbsoluteOffset {
                x: None,
                y: Some(y),
            });
        }
    }
}
