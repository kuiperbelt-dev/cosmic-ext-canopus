//! Whether the computer is backed up. The window, the panel's popup and the runner's notifications all go by this.

use std::path::PathBuf;

use backups_core::Time;

use crate::{Problem, Schedule, State, Status, Step, Trouble};

const DAY: i64 = 24 * 3600;
/// By hand, and with another program, a backup of the last week counts.
const LATELY: i64 = 7 * DAY;
/// With a next time set, a status older than this means that nothing runs.
const STALE: i64 = 20 * 60;
/// Failed tries at a server before it is worth attention.
const TRIES: u32 = 3;

/// Who is to make the backups of this computer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum By {
    Us(Schedule),
    /// Another program, or none.
    Other {
        /// Whether its schedule is on; `None` when that is not known.
        on: Option<bool>,
        /// Its last backup, as far as is known.
        last: Option<Time>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Standing {
    Running(Step),
    /// The timer does not run the runner.
    NotRunning,
    /// Another program holds our runs back, and the last backup is recent.
    Paused,
    /// Another program makes the backups, and made one lately.
    Theirs,
    /// Nobody is known to back the computer up.
    Unprotected,
    /// The backups are damaged, or a restore test found other contents.
    Damaged(Problem),
    DiskFull,
    /// There is no backup yet; with what is in the way, if anything.
    Never(Option<Problem>),
    /// Backups cannot be made.
    Failed(Problem),
    /// The last backup is too old, with no cause known.
    Old(Time),
    /// Backups are made, without these folders and disks.
    Except(Vec<PathBuf>),
    BackedUp,
}

impl Standing {
    /// Whether it is worth attention.
    pub fn warns(&self) -> bool {
        !matches!(
            self,
            Standing::Running(_) | Standing::Paused | Standing::Theirs | Standing::BackedUp
        )
    }
}

/// Whether a backup of `last` is recent enough for the schedule to call the computer backed up: not older than twice
/// the time between two, and a day at least; a week by hand.
pub fn recent(schedule: Schedule, last: Time, now: Time) -> bool {
    let limit = match schedule {
        Schedule::Hourly => DAY,
        Schedule::Daily { .. } => 2 * DAY,
        Schedule::Weekly { .. } => 14 * DAY,
        Schedule::Manual => LATELY,
    };
    now.secs() - last.secs() <= limit
}

/// Whether the runner should have looked by now and has not: a next time was set, or a day has gone by. By hand
/// there is no timer to miss.
pub fn stale(status: &Status, schedule: Schedule, now: Time) -> bool {
    if matches!(status.state, State::Running { .. }) || status.tick == Time::default() {
        return false;
    }
    let silent = now.secs() - status.tick.secs();
    (status.next.is_some() && silent > STALE) || (schedule != Schedule::Manual && silent > DAY)
}

/// Whether it is normal for a while, and not worth attention yet.
pub fn passes(trouble: &Trouble, now: Time) -> bool {
    match trouble.what {
        Problem::Stopped => true,
        Problem::ServerAway { tries } => tries < TRIES,
        // Another program is using the backups.
        Problem::Locked => now.secs() - trouble.since.secs() < DAY,
        _ => false,
    }
}

pub fn standing(status: &Status, by: By, now: Time) -> Standing {
    let schedule = match by {
        By::Us(schedule) => schedule,
        By::Other { on, last } => {
            let lately = last.is_some_and(|t| now.secs() - t.secs() <= LATELY);
            return match on != Some(false) && lately {
                true => Standing::Theirs,
                false => Standing::Unprotected,
            };
        }
    };
    if let State::Running { step, .. } = status.state {
        return Standing::Running(step);
    }
    if stale(status, schedule, now) {
        return Standing::NotRunning;
    }
    let good = status.last_good.as_ref().map(|g| g.time);
    let lately = good.is_some_and(|t| recent(schedule, t, now));
    if matches!(status.state, State::Held(_)) && !status.overdue && lately {
        return Standing::Paused;
    }
    let mut damaged = None;
    let mut full = false;
    let mut failed = None;
    let mut except: Vec<PathBuf> = Vec::new();
    for trouble in status.troubles() {
        match &trouble.what {
            Problem::Damaged(_) | Problem::TestFailed { .. } => {
                damaged.get_or_insert_with(|| trouble.what.clone());
            }
            Problem::DiskFull => full = true,
            Problem::FolderGone(folder)
            | Problem::FolderEmpty { folder, .. }
            | Problem::DiskGone { folder, .. } => {
                if !except.contains(folder) {
                    except.push(folder.clone());
                }
            }
            // Only removing or checking waits.
            Problem::FarFewer(_) | Problem::Unchecked(_) => {}
            _ => {
                if !passes(trouble, now) {
                    failed.get_or_insert_with(|| trouble.what.clone());
                }
            }
        }
    }
    if let Some(damaged) = damaged {
        return Standing::Damaged(damaged);
    }
    if full {
        return Standing::DiskFull;
    }
    let Some(good) = good else {
        return Standing::Never(failed);
    };
    match failed {
        Some(problem) => Standing::Failed(problem),
        None if status.overdue || !lately => Standing::Old(good),
        None if !except.is_empty() => Standing::Except(except),
        None => Standing::BackedUp,
    }
}
