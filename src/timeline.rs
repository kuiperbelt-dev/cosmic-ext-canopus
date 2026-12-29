//! The backups of one series, by day, newest first.

use backups_core::{Archive, ArchiveId, ArchiveState, Mark, Time};
use chrono::Datelike;

use crate::fl;
use crate::words;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moment {
    pub archive: ArchiveId,
    pub label: String,
    pub changed: bool,
    pub ready: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Group {
    pub title: String,
    pub moments: Vec<Moment>,
}

/// Whether something below the open folder differs from the backup before. `false` also while that is not known.
fn changed(archive: &Archive, marks: &[Mark]) -> bool {
    archive.state == ArchiveState::Ready
        && marks
            .iter()
            .find(|m| m.archive == archive.id)
            .is_some_and(|m| m.changes.any())
}

/// `archives` newest first. Today and yesterday show times; older days show the date, with the time where a day has
/// more than one backup.
pub fn groups(archives: &[Archive], marks: &[Mark], now: Time) -> Vec<Group> {
    let date = |t: Time| words::local(t).date_naive();
    let mut groups: Vec<Group> = Vec::new();
    for (n, archive) in archives.iter().enumerate() {
        let t = words::local(archive.time);
        let today = words::local(now);
        let ago = words::days_ago(archive.time, now);
        let title = match ago {
            i64::MIN..=0 => fl!("today"),
            1 => fl!("yesterday"),
            _ if (t.year(), t.month()) == (today.year(), today.month()) => fl!("this-month"),
            _ if t.year() == today.year() => t.format("%B").to_string(),
            _ => t.format("%B %Y").to_string(),
        };
        let twice = [n.checked_sub(1), Some(n + 1)]
            .into_iter()
            .flatten()
            .filter_map(|i| archives.get(i))
            .any(|other| date(other.time) == date(archive.time));
        let label = if ago <= 1 {
            words::clock_time(archive.time)
        } else if twice {
            format!(
                "{}, {}",
                t.format("%a, %b %-d"),
                words::clock_time(archive.time)
            )
        } else {
            t.format("%a, %b %-d").to_string()
        };
        let moment = Moment {
            archive: archive.id,
            label,
            changed: changed(archive, marks),
            ready: archive.state == ArchiveState::Ready,
        };
        match groups.last_mut() {
            Some(group) if group.title == title => group.moments.push(moment),
            _ => groups.push(Group {
                title,
                moments: vec![moment],
            }),
        }
    }
    groups
}
