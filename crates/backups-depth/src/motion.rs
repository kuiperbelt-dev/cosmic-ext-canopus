//! Moving along the line: a critically damped spring, which never swings past its target.

/// How hard the spring pulls, per second. A step of one card is 95% done after half a second.
const PULL: f32 = 9.5;
/// The most time one frame may move things by, two 60 Hz frames. When frames come later than that, a move takes
/// longer instead of jumping.
const LONGEST_STEP: f32 = 0.034;
/// A move is at most this fast, in cards per second, unless it would then take longer than `LONGEST_TRIP`.
const TOP_SPEED: f32 = 12.0;
/// Seconds at top speed for a move of any length.
const LONGEST_TRIP: f32 = 2.5;
/// Closer than this, in cards, and slower than `STILL` per second, the move is over. Both are far below a pixel a frame.
const THERE: f32 = 0.001;
const STILL: f32 = 0.02;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flight {
    position: f32,
    speed: f32,
    target: f32,
    top: f32,
    last: f32,
}

impl Flight {
    /// At rest at card `at` of `count`.
    pub fn new(at: usize, count: usize) -> Flight {
        let last = count.saturating_sub(1) as f32;
        let position = (at as f32).min(last);
        Flight {
            position,
            speed: 0.0,
            target: position,
            top: TOP_SPEED,
            last,
        }
    }

    pub fn position(&self) -> f32 {
        self.position
    }

    /// The card the move ends at.
    pub fn target(&self) -> usize {
        self.target.round() as usize
    }

    /// At rest on a card.
    pub fn at_rest(&self) -> bool {
        self.position == self.target && self.speed == 0.0 && self.target.fract() == 0.0
    }

    /// Not moving, on a card or between two.
    pub fn still(&self) -> bool {
        self.position == self.target && self.speed == 0.0
    }

    pub fn go_to(&mut self, card: usize) {
        self.aim(card as f32);
    }

    /// Moves the target by whole cards, from the nearest one.
    pub fn go_by(&mut self, cards: i32) {
        self.aim(self.target.round() + cards as f32);
    }

    /// Moves the target freely, by parts of a card. `settle` ends it.
    pub fn drag(&mut self, cards: f32) {
        self.aim(self.target + cards);
    }

    pub fn settle(&mut self) {
        self.aim(self.target.round());
    }

    /// Ends the move at once, without the way there.
    pub fn cut(&mut self) {
        self.target = self.target.round();
        self.position = self.target;
        self.speed = 0.0;
    }

    /// `cards` more (or, negative, fewer) came before the ones on screen, and there are `count` now. The move goes on,
    /// with the same card in front.
    pub fn shift(&mut self, cards: isize, count: usize) {
        self.last = count.saturating_sub(1) as f32;
        self.position = (self.position + cards as f32).clamp(0.0, self.last);
        self.target = (self.target + cards as f32).clamp(0.0, self.last);
    }

    fn aim(&mut self, target: f32) {
        self.target = target.clamp(0.0, self.last);
        let far = (self.target - self.position).abs();
        self.top = TOP_SPEED.max(far / LONGEST_TRIP);
    }

    /// Moves on by `dt` seconds.
    pub fn step(&mut self, dt: f32) {
        if self.still() {
            return;
        }
        let dt = dt.clamp(0.0, LONGEST_STEP);
        let from = self.position - self.target;
        // The exact course of the spring, so that it does not depend on how often it is asked.
        let b = self.speed + PULL * from;
        let decay = (-PULL * dt).exp();
        let mut position = self.target + (from + b * dt) * decay;
        let mut speed = (self.speed - PULL * b * dt) * decay;
        let far = self.top * dt;
        if (position - self.position).abs() > far {
            position = self.position + far.copysign(position - self.position);
            speed = speed.clamp(-self.top, self.top);
        }
        if (position - self.target).abs() < THERE && speed.abs() < STILL {
            (position, speed) = (self.target, 0.0);
        }
        (self.position, self.speed) = (position, speed);
    }
}
