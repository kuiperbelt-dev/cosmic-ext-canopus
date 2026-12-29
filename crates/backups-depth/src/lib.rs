//! Cards along a line that recedes from the bottom left to the top right: how they move, where they are, how they
//! fade, and drawing them into memory.
//!
//! Plain numbers and pixels, no GUI types and nothing of backups, so that another program can draw its cards with it.
//! Depth is counted in cards: 0 is the front, 1 the next one behind it, -1 has left past the viewer.

mod motion;
mod paint;
mod place;

pub use motion::Flight;
pub use paint::{Canvas, Color, Picture, Tint};
pub use place::{BEHIND, Rect, Stage, fade, leaving};
