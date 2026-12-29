//! Which backups are kept. Counts, never ages.

use backups_core::{ArchiveId, ArchiveInfo, Time};
use chrono::{DateTime, NaiveDateTime, TimeZone};
use serde::{Deserialize, Serialize};

use crate::Set;

const HOUR: i64 = 3600;
const DAY: i64 = 24 * HOUR;

/// Every one of a kind is kept.
pub const ALL: u32 = u32::MAX;

/// How many of each kind are kept, as borg counts them, in local time.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Keep {
    /// Nothing is ever removed.
    pub everything: bool,
    pub hourly: u32,
    pub daily: u32,
    pub weekly: u32,
    pub monthly: u32,
    pub yearly: u32,
}

impl Keep {
    pub const STANDARD: Keep = Keep {
        everything: false,
        hourly: 24,
        daily: 30,
        weekly: 52,
        monthly: ALL,
        yearly: 0,
    };
    pub const LESS: Keep = Keep {
        everything: false,
        hourly: 24,
        daily: 7,
        weekly: 4,
        monthly: 6,
        yearly: 0,
    };
    pub const EVERYTHING: Keep = Keep {
        everything: true,
        ..Keep::STANDARD
    };
}

impl Default for Keep {
    fn default() -> Keep {
        Keep::STANDARD
    }
}

/// The rule that holds on to a backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reason {
    Everything,
    /// One of the newest three.
    Newest,
    Hourly,
    Daily,
    Weekly,
    Monthly,
    Yearly,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct KeepPlan {
    /// Newest first.
    pub keep: Vec<(ArchiveId, Reason)>,
    /// Newest first.
    pub remove: Vec<ArchiveId>,
}

/// The newest backups that stay whatever the rule says.
const NEWEST: usize = 3;

/// What the rule keeps and removes of `ours`, the full backups of one set.
///
/// `last` are the times of the last backups that hold something the newer ones do not, as in `Status::last_with`: as if no
/// newer backup had been made, the rule keeps what it kept then too.
pub fn plan<Tz: TimeZone>(keep: &Keep, ours: &[ArchiveInfo], last: &[Time], tz: &Tz) -> KeepPlan {
    let mut newest_first: Vec<&ArchiveInfo> = ours.iter().collect();
    newest_first.sort_by_key(|a| std::cmp::Reverse(a.time));
    let mut why = reasons(keep, &newest_first, tz);
    for last in last {
        let newer = newest_first.partition_point(|a| a.time > *last);
        let then = reasons(keep, &newest_first[newer..], tz);
        for (why, then) in why[newer..].iter_mut().zip(then) {
            *why = why.or(then);
        }
    }
    let mut out = KeepPlan::default();
    for (archive, reason) in newest_first.iter().zip(why) {
        match reason {
            Some(reason) => out.keep.push((archive.id, reason)),
            None => out.remove.push(archive.id),
        }
    }
    out
}

/// Which rule keeps each of the backups. The rules are borg prune's: each takes the newest backup of each of its periods
/// that no earlier rule took, and the oldest one while it has places left.
fn reasons<Tz: TimeZone>(
    keep: &Keep,
    newest_first: &[&ArchiveInfo],
    tz: &Tz,
) -> Vec<Option<Reason>> {
    if keep.everything {
        return vec![Some(Reason::Everything); newest_first.len()];
    }
    let local: Vec<NaiveDateTime> = newest_first
        .iter()
        .map(|a| {
            let utc = DateTime::from_timestamp(a.time.secs(), 0).unwrap_or_default();
            utc.with_timezone(tz).naive_local()
        })
        .collect();
    let mut why: Vec<Option<Reason>> = vec![None; newest_first.len()];
    let rules = [
        (keep.hourly, Reason::Hourly, "%Y-%m-%d %H"),
        (keep.daily, Reason::Daily, "%Y-%m-%d"),
        (keep.weekly, Reason::Weekly, "%G-%V"),
        (keep.monthly, Reason::Monthly, "%Y-%m"),
        (keep.yearly, Reason::Yearly, "%Y"),
    ];
    for (count, reason, period) in rules {
        if count == 0 {
            continue;
        }
        let mut last = None;
        let mut kept = 0;
        for (i, time) in local.iter().enumerate() {
            let this = time.format(period).to_string();
            if last.as_ref() == Some(&this) {
                continue;
            }
            last = Some(this);
            if why[i].is_none() {
                why[i] = Some(reason);
                kept += 1;
                if kept == count {
                    break;
                }
            }
        }
        if count != ALL
            && kept < count
            && let Some(oldest) = why.last_mut()
        {
            oldest.get_or_insert(reason);
        }
    }
    for why in why.iter_mut().take(NEWEST) {
        why.get_or_insert(Reason::Newest);
    }
    why
}

/// Why nothing is removed although the rule would.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Held {
    /// The rule was changed, so many would go, which is more than half, and the user did not say yes to it.
    Unconfirmed(u32),
    /// Our newest backup is of this time, more than a day from now: a clock is wrong.
    Clock(Time),
    /// The rule was changed less than an hour ago.
    Changed,
    /// The user has not said yet whether a backup with far fewer files is right.
    FarFewer,
    /// The backups are damaged, or the last restore test failed.
    Damaged,
    /// Removing them failed. It is tried again after the next backup.
    Failed,
}

/// Those of `ours` that the rule is about. The others stay, and no other one goes because of them.
pub fn counting(set: &Set, mut ours: Vec<ArchiveInfo>) -> Vec<ArchiveInfo> {
    ours.retain(|a| !set.not_counted.contains(&a.id));
    ours
}

/// The backups dated over a day after `now`.
pub fn ahead(ours: &[ArchiveInfo], now: Time) -> Vec<ArchiveId> {
    let ahead = ours.iter().filter(|a| a.time.secs() > now.secs() + DAY);
    ahead.map(|a| a.id).collect()
}

/// What the next removal takes, with all guards applied, or every reason why it takes nothing. The dates the window
/// shows and the names the runner removes both come from here. `ours` as `counting` has them. `applied` is the rule of
/// the last removal; for `last` see `plan`.
pub fn removal<Tz: TimeZone>(
    set: &Set,
    ours: &[ArchiveInfo],
    now: Time,
    applied: Option<Keep>,
    last: &[Time],
    tz: &Tz,
) -> Result<Vec<ArchiveId>, Vec<Held>> {
    let remove = plan(&set.keep, ours, last, tz).remove;
    if remove.is_empty() {
        return Ok(remove);
    }
    let mut held = Vec::new();
    if let Some(newest) = ours.iter().map(|a| a.time).max()
        && !ahead(ours, now).is_empty()
    {
        held.push(Held::Clock(newest));
    }
    if set
        .keep_changed
        .is_some_and(|t| t <= now && now.secs() - t.secs() < HOUR)
    {
        held.push(Held::Changed);
    }
    // Under a rule that held before, many go only when many have come, or when removing was held up.
    let changed = match applied {
        Some(applied) => applied != set.keep,
        None => set.keep_changed.is_some(),
    };
    if changed && remove.len() * 2 > ours.len() && set.keep_confirmed != Some(set.keep) {
        held.push(Held::Unconfirmed(remove.len() as u32));
    }
    if held.is_empty() {
        Ok(remove)
    } else {
        Err(held)
    }
}
