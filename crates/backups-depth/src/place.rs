//! Where a card is on the screen, and how much of it is lost in the distance.

/// How many cards are seen behind the front one. At this depth nothing is left of a card.
pub const BEHIND: usize = 24;
/// How much smaller things get with each card of depth.
const SHRINK: f32 = 0.15;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Rect {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl Rect {
    pub fn right(&self) -> f32 {
        self.x + self.width
    }

    pub fn bottom(&self) -> f32 {
        self.y + self.height
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        x >= self.x && x < self.right() && y >= self.y && y < self.bottom()
    }

    /// Wider by `by` on every side.
    pub fn grow(&self, by: f32) -> Rect {
        Rect {
            x: self.x - by,
            y: self.y - by,
            width: self.width + 2.0 * by,
            height: self.height + 2.0 * by,
        }
    }
}

/// The room for all cards: the front one at the bottom left, and the point everything recedes to at the upper right.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Stage {
    pub front: Rect,
    pub far: (f32, f32),
}

impl Stage {
    pub fn new(width: f32, height: f32) -> Stage {
        let top = (height * 0.2).round();
        Stage {
            front: Rect {
                x: 0.0,
                y: top,
                width: (width * 0.68).round(),
                height: height - top,
            },
            far: (width * 0.88, height * 0.02),
        }
    }

    pub fn scale(depth: f32) -> f32 {
        1.0 / (1.0 + SHRINK * depth.max(-1.0))
    }

    /// Where a point of the front plane is at `depth`.
    pub fn point(&self, (x, y): (f32, f32), depth: f32) -> (f32, f32) {
        let s = Stage::scale(depth);
        (
            self.far.0 + (x - self.far.0) * s,
            self.far.1 + (y - self.far.1) * s,
        )
    }

    pub fn card(&self, depth: f32) -> Rect {
        let s = Stage::scale(depth);
        let (x, y) = self.point((self.front.x, self.front.y), depth);
        Rect {
            x,
            y,
            width: self.front.width * s,
            height: self.front.height * s,
        }
    }

    /// The depth of the card that a click at this point is on, when card 0 is at `depth` and each next one is one
    /// deeper.
    pub fn card_at(&self, x: f32, y: f32, depth: f32, count: usize) -> Option<usize> {
        let first = (-depth - 0.5).ceil().max(0.0) as usize;
        (first..count)
            .take(BEHIND + 1)
            .find(|n| self.card(depth + *n as f32).contains(x, y))
    }
}

/// How much of a card at `depth` has become background, 0 to 1.
pub fn fade(depth: f32) -> f32 {
    let near = (1.0 - depth.max(0.0) / BEHIND as f32).max(0.0);
    1.0 - near.powf(1.8)
}

/// How much is left of a card that passes the viewer: 1 at the front, 0 one card further.
pub fn leaving(depth: f32) -> f32 {
    let left = (1.0 + depth).clamp(0.0, 1.0);
    left * left
}
