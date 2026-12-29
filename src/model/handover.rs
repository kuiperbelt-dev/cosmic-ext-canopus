//! A set made from what another program had: Vorta's folders, rules, compression, schedule and keeping.

use backups_import::{Profile, Schedule as Theirs, Unit, summary};
use backups_plan::{Group, Keep, Schedule, Set};

/// The nearest schedule of ours that is at least as often.
pub fn schedule(theirs: &Theirs) -> Schedule {
    match theirs {
        Theirs::DailyAt { hour, minute } => Schedule::Daily {
            hour: *hour,
            minute: *minute,
        },
        Theirs::Every { count, unit } => match unit {
            Unit::Minutes | Unit::Hours => Schedule::Hourly,
            Unit::Days if *count <= 1 => Schedule::Daily {
                hour: 12,
                minute: 0,
            },
            Unit::Days | Unit::Weeks => Schedule::weekly(chrono::Weekday::Mon, 12, 0),
        },
        // Vorta is set to manual to make room for this app: that is no wish for backups by hand.
        Theirs::Off | Theirs::Unknown(_) => Schedule::Hourly,
    }
}

/// Hours in `10H`, `2d`, `1w`, `1m` or `1y`, as borg takes `--keep-within`.
fn hours(within: &str) -> Option<u32> {
    let within = within.trim();
    let unit = within.chars().last()?;
    let n: u32 = within.strip_suffix(unit)?.parse().ok()?;
    let each = match unit {
        'H' => 1,
        'd' => 24,
        'w' => 24 * 7,
        'm' => 24 * 31,
        'y' => 24 * 365,
        _ => return None,
    };
    n.checked_mul(each)
}

pub fn keep(theirs: &backups_import::Keep) -> Keep {
    if !theirs.remove_old {
        return Keep::EVERYTHING;
    }
    // Borg reads -1 as all of a kind.
    let within = theirs.within.as_deref().and_then(hours).unwrap_or(0);
    Keep {
        everything: false,
        hourly: theirs.hourly.max(within),
        daily: theirs.daily,
        weekly: theirs.weekly,
        monthly: theirs.monthly,
        yearly: theirs.yearly,
    }
}

/// Fills `set` from `profile`. Returns what stays behind, in words.
pub fn take(set: &mut Set, profile: &Profile) -> Vec<String> {
    set.roots = profile.folders.clone();
    // Exactly their rules: our groups are off and offered.
    set.skip.groups = Group::ALL.iter().map(|g| (*g, false)).collect();
    let exclusions = &profile.exclusions;
    let patterns = exclusions
        .patterns
        .iter()
        .chain(
            exclusions
                .presets
                .iter()
                .filter(|p| p.enabled)
                .flat_map(|p| &p.patterns),
        )
        .map(|text| backups_import::Rule {
            text: text.clone(),
            enabled: true,
        });
    set.skip.rules = exclusions.custom.iter().cloned().chain(patterns).collect();
    set.skip.if_present = exclusions
        .if_present
        .iter()
        .filter(|r| r.enabled)
        .map(|r| r.text.clone())
        .collect();
    set.schedule = schedule(&profile.schedule);
    set.keep = keep(&profile.keep);
    set.keep_confirmed = Some(set.keep);
    if !profile.compression.is_empty() {
        set.compression = profile.compression.clone();
    }
    set.unencrypted = profile.encrypted == Some(false);
    // Their removal goes by how names begin, and must not take ours.
    let theirs = profile.keep.prefix.as_str();
    if !theirs.is_empty() && format!("{}-", set.prefix).starts_with(theirs) {
        set.prefix = format!("_{}", set.prefix);
    }
    summary(profile)
        .stays
        .iter()
        .map(|left| left.what.clone())
        .collect()
}

impl crate::model::Model {
    /// Whether the other program's own removal matches our archive names too.
    pub(super) fn their_removal_takes_ours(&self) -> bool {
        self.their_prefix
            .as_ref()
            .is_some_and(|prefix| prefix.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_schedule_is_at_least_as_often() {
        let every = |count, unit| schedule(&Theirs::Every { count, unit });
        assert_eq!(every(3, Unit::Hours), Schedule::Hourly);
        assert_eq!(
            every(1, Unit::Days),
            Schedule::Daily {
                hour: 12,
                minute: 0
            }
        );
        assert_eq!(schedule(&Theirs::Off), Schedule::Hourly);
    }
}
