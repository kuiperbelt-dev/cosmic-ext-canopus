//! How long each hold of borg's lock may be, and how far apart holds are, from how long they turned out to be.

use std::time::Duration;

/// A hold this long is close to the half second that none should pass.
const NEAR: Duration = Duration::from_millis(450);
/// A hold this long leaves a waiting borg, with its one second of patience, hardly a chance.
const DANGER: Duration = Duration::from_millis(800);
/// Holds below this let the pace recover. The budget and one request stay under it.
const EASY: Duration = Duration::from_millis(400);
/// Easy holds in a row before the pace recovers a step.
const CALM: u32 = 8;

/// How long one request should take at most, and the least it shrinks to.
const SLICE: Duration = Duration::from_millis(150);
const SLICE_LEAST: Duration = Duration::from_millis(40);
/// The lock is let go after the request during which this much time has passed.
const BUDGET: Duration = Duration::from_millis(300);
const BUDGET_LEAST: Duration = Duration::from_millis(50);
/// A waiting borg tries every 0.2 seconds, so the lock stays free for longer than that after every hold.
pub(crate) const GAP: Duration = Duration::from_millis(300);
const GAP_MOST: Duration = Duration::from_millis(2000);

#[derive(Debug)]
pub(crate) struct Pace {
    slice: Duration,
    budget: Duration,
    gap: Duration,
    calm: u32,
    /// Long holds in a row with the slice already at its least.
    long_at_least: u32,
    last: Duration,
    slow: bool,
}

impl Default for Pace {
    fn default() -> Pace {
        Pace {
            slice: SLICE,
            budget: BUDGET,
            gap: GAP,
            calm: 0,
            long_at_least: 0,
            last: Duration::ZERO,
            slow: false,
        }
    }
}

impl Pace {
    /// Takes note of one hold, from taking the lock to its release.
    pub fn held(&mut self, held: Duration) {
        self.last = held;
        if held >= NEAR {
            self.calm = 0;
            if self.slice == SLICE_LEAST {
                self.long_at_least += 1;
            }
            // Smaller requests did not help: opening alone takes too long.
            self.slow |= held >= DANGER || self.long_at_least >= 2;
            self.slice = (self.slice / 2).max(SLICE_LEAST);
            self.budget = (self.budget / 2).max(BUDGET_LEAST);
            self.gap = (self.gap * 3 / 2).min(GAP_MOST);
        } else if held <= EASY {
            self.calm += 1;
            if self.calm >= CALM {
                self.calm = 0;
                self.long_at_least = 0;
                self.slow = false;
                self.slice = (self.slice * 3 / 2).min(SLICE);
                self.budget = (self.budget * 3 / 2).min(BUDGET);
                self.gap = (self.gap * 2 / 3).max(GAP);
            }
        } else {
            self.calm = 0;
        }
    }

    /// Opening takes too long for small steps to help: one request for each opening, far apart, and none when a backup
    /// is due.
    pub fn slow(&self) -> bool {
        self.slow
    }

    pub fn slice(&self) -> Duration {
        self.slice
    }

    pub fn budget(&self) -> Duration {
        if self.slow {
            Duration::ZERO
        } else {
            self.budget
        }
    }

    /// How long the lock stays free after a hold.
    pub fn gap(&self) -> Duration {
        if self.slow {
            (self.last * 3).max(GAP_MOST)
        } else {
            self.gap
        }
    }
}
