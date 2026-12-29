//! When the next backup is to be made.

use backups_core::Time;
use chrono::{DateTime, Datelike, TimeDelta, TimeZone, Weekday};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Schedule {
    #[default]
    Hourly,
    Daily {
        hour: u8,
        minute: u8,
    },
    Weekly {
        /// 0 is Monday.
        weekday: u8,
        hour: u8,
        minute: u8,
    },
    /// Only by hand.
    Manual,
}

impl Schedule {
    pub fn weekly(weekday: Weekday, hour: u8, minute: u8) -> Schedule {
        Schedule::Weekly {
            weekday: weekday.num_days_from_monday() as u8,
            hour,
            minute,
        }
    }

    /// The schedule as the reader is told it, so that it pauses around our runs.
    pub fn expected<Tz: TimeZone>(self, now: DateTime<Tz>) -> backups_core::Schedule {
        use backups_core::Schedule as Theirs;
        match self {
            Schedule::Hourly => Theirs::Every { seconds: 3600 },
            Schedule::Daily { hour, minute } => now
                .date_naive()
                .and_hms_opt(hour.into(), minute.into(), 0)
                .and_then(|at| now.timezone().from_local_datetime(&at).earliest())
                .map_or(Theirs::Unknown, |at| Theirs::Daily { at: at.timestamp() }),
            // The reader knows no weekly times, and a week from the last backup is near enough.
            Schedule::Weekly { .. } => Theirs::Every {
                seconds: 7 * 24 * 3600,
            },
            Schedule::Manual => Theirs::Manual,
        }
    }
}

/// How the last runs went.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct History {
    /// When the last good backup started.
    pub good: Option<Time>,
    /// When the last run that tried to back up ended.
    pub tried: Option<Time>,
    /// Failed tries since the last good one.
    pub failures: u32,
    pub retry: Retry,
}

/// What follows a failed try.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Retry {
    /// After 5, 10, 20 and 40 minutes, then hourly.
    #[default]
    Soon,
    /// Not before the next time it is due.
    #[serde(alias = "Never")]
    NextDue,
}

/// What the computer is doing now.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Conditions {
    /// The user asked for a backup now.
    pub asked: bool,
    /// The charge in percent while on battery; `None` on mains power.
    pub battery: Option<u8>,
    /// The repository is on a server.
    pub remote: bool,
    pub metered: bool,
    /// The set may use a metered network.
    pub metered_allowed: bool,
    /// The name of the disk of the repository, while it is not there.
    pub disk_away: Option<String>,
}

/// Why a backup that is due does not start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    Disk(String),
    Power,
    Network,
    Keyring,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Due {
    Now,
    At(Time),
    Waiting(Why),
    /// Nothing is scheduled.
    ByHand,
}

const HOUR: i64 = 3600;
/// Minutes to wait after the first failed tries; after those, an hour.
const RETRIES: [i64; 4] = [5, 10, 20, 40];

/// The first time after `after` that the schedule names, for one that names times of day.
fn next_time<Tz: TimeZone>(
    tz: &Tz,
    after: Time,
    hour: u8,
    minute: u8,
    weekday: Option<u8>,
) -> Option<Time> {
    let from = tz.timestamp_opt(after.secs(), 0).single()?.date_naive();
    from.iter_days().take(9).find_map(|day| {
        if weekday.is_some_and(|w| u32::from(w) != day.weekday().num_days_from_monday()) {
            return None;
        }
        let naive = day.and_hms_opt(hour.into(), minute.into(), 0)?;
        // In the hour that summer time skips, an hour later stands for it; of an hour that comes twice, the first.
        let local = tz.from_local_datetime(&naive).earliest().or_else(|| {
            tz.from_local_datetime(&(naive + TimeDelta::hours(1)))
                .earliest()
        })?;
        let time = Time::from_secs(local.timestamp());
        (time > after).then_some(time)
    })
}

/// The first time after `after` that a backup is due.
fn follows<Tz: TimeZone>(schedule: &Schedule, tz: &Tz, after: Time) -> Option<Time> {
    match *schedule {
        Schedule::Hourly => Some(Time::from_secs(after.secs() + HOUR)),
        Schedule::Daily { hour, minute } => next_time(tz, after, hour, minute, None),
        Schedule::Weekly {
            weekday,
            hour,
            minute,
        } => next_time(tz, after, hour, minute, Some(weekday)),
        Schedule::Manual => None,
    }
}

pub fn due<Tz: TimeZone>(
    schedule: &Schedule,
    history: &History,
    now: DateTime<Tz>,
    conditions: &Conditions,
) -> Due {
    let tz = now.timezone();
    let now = Time::from_secs(now.timestamp());
    let away = || {
        conditions
            .disk_away
            .clone()
            .map(|label| Due::Waiting(Why::Disk(label)))
    };
    if conditions.asked {
        return away().unwrap_or(Due::Now);
    }
    if *schedule == Schedule::Manual {
        return Due::ByHand;
    }
    // A time in the future is from a clock that was put back, and counts for nothing.
    let good = history.good.filter(|t| *t <= now);
    let tried = history.tried.filter(|t| *t <= now);
    let mut at = good.and_then(|t| follows(schedule, &tz, t)).unwrap_or(now);
    if history.failures > 0
        && let Some(tried) = tried
    {
        match history.retry {
            Retry::Soon => {
                let minutes = RETRIES
                    .get(history.failures as usize - 1)
                    .copied()
                    .unwrap_or(HOUR / 60);
                at = at.max(Time::from_secs(tried.secs() + minutes * 60));
            }
            Retry::NextDue => at = at.max(follows(schedule, &tz, tried).unwrap_or(at)),
        }
    }
    if at > now {
        return Due::At(at);
    }
    if let Some(waiting) = away() {
        return waiting;
    }
    if let Some(charge) = conditions.battery {
        let old = good.is_none_or(|t| now.secs() - t.secs() >= 24 * HOUR);
        if !(old && charge > 30) {
            return Due::Waiting(Why::Power);
        }
    }
    if conditions.remote && conditions.metered && !conditions.metered_allowed {
        return Due::Waiting(Why::Network);
    }
    Due::Now
}
