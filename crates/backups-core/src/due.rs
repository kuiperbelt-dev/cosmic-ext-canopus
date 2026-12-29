//! When another program's next backup is due, and the minutes around it that reading leaves free. All times are in
//! seconds since 1970.

/// A pause takes at most this part of the time between two backups, so that reading gets on however often they come.
const SHARE: i64 = 5;
/// The most a pause takes, and the most of it that comes before the due time.
const PAUSE: i64 = 5 * 60;
const LEAD: i64 = 60;

/// What is known about the times the other program backs up at.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Schedule {
    /// Nothing is known: the times of the archives say, when they are regular.
    #[default]
    Unknown,
    /// Backups are made by hand.
    Manual,
    /// This long after the last backup ended.
    Every { seconds: i64 },
    /// Once a day. `at` is one time it is due, as an instant.
    Daily { at: i64 },
}

/// The newest backup.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Newest {
    pub start: i64,
    pub end: i64,
}

/// Regular due times: `first`, and every `period` after it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Rhythm {
    pub period: i64,
    first: i64,
    /// `first` is one of many due times, earlier ones too.
    always: bool,
}

/// The rhythm of the other program. `archives` are the start times of the archives, newest first.
pub(crate) fn rhythm(
    schedule: Schedule,
    archives: &[i64],
    newest: Option<Newest>,
) -> Option<Rhythm> {
    match schedule {
        Schedule::Manual => None,
        Schedule::Every { seconds } => {
            let newest = newest?;
            // The one after the next counts from the end of the next, which takes about as long as this one.
            (seconds > 0).then_some(Rhythm {
                period: seconds + (newest.end - newest.start).clamp(0, 24 * 3600),
                first: newest.end + seconds,
                always: false,
            })
        }
        Schedule::Daily { at } => Some(Rhythm {
            period: 24 * 3600,
            first: at,
            always: true,
        }),
        Schedule::Unknown => {
            let step = regular(archives)?;
            // Start to start, as the archives are.
            Some(Rhythm {
                period: step,
                first: newest?.start + step,
                always: false,
            })
        }
    }
}

/// The step between the last archives, when most of the steps are alike.
fn regular(archives: &[i64]) -> Option<i64> {
    let mut steps: Vec<i64> = archives.windows(2).take(8).map(|w| w[0] - w[1]).collect();
    if steps.len() < 4 {
        return None;
    }
    steps.sort_unstable();
    let middle = steps[steps.len() / 2];
    if !(10 * 60..=7 * 24 * 3600).contains(&middle) {
        return None;
    }
    let near = (middle / 10).max(5 * 60);
    let alike = steps
        .iter()
        .filter(|s| (**s - middle).abs() <= near)
        .count();
    (alike * 10 >= steps.len() * 7).then_some(middle)
}

impl Rhythm {
    /// How long before and after a due time reading pauses.
    fn around(&self) -> (i64, i64) {
        let whole = (self.period / SHARE).min(PAUSE);
        let lead = (whole / 4).min(LEAD);
        (lead, whole - lead)
    }

    /// The due time that reading is to pause for now.
    pub fn pause(&self, now: i64) -> Option<i64> {
        let (lead, after) = self.around();
        let steps = (now - after - self.first).div_euclid(self.period) + 1;
        let steps = if self.always { steps } else { steps.max(0) };
        let due = self.first + steps * self.period;
        (now >= due - lead && now < due + after).then_some(due)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const H: i64 = 3600;
    /// Hourly archives, the newest at 10 h.
    const HOURLY: [i64; 6] = [10 * H, 9 * H, 8 * H, 7 * H, 6 * H, 5 * H];

    fn newest(start: i64, took: i64) -> Option<Newest> {
        Some(Newest {
            start,
            end: start + took,
        })
    }

    fn hourly() -> Rhythm {
        rhythm(Schedule::Unknown, &HOURLY, newest(10 * H, 0)).unwrap()
    }

    #[test]
    fn reading_pauses_from_a_minute_before_a_backup_until_some_after() {
        let r = hourly();
        assert_eq!(r.pause(11 * H - 61), None);
        assert_eq!(r.pause(11 * H - 60), Some(11 * H));
        assert_eq!(r.pause(11 * H + 239), Some(11 * H));
        assert_eq!(r.pause(11 * H + 240), None);
        // The next one, when that did not come.
        assert_eq!(r.pause(12 * H), Some(12 * H));
    }
}
