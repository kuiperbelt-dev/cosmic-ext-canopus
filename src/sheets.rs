//! The past of one folder as a pile of sheets: backups in a row in which the folder is the same are one sheet.

use std::collections::HashMap;

use backups_core::{Archive, ArchiveId, ArchiveState, Changes, Mark, Time};

use crate::fl;
use crate::words;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sheet {
    /// Newest first, never empty.
    pub archives: Vec<ArchiveId>,
    pub newest: Time,
    pub oldest: Time,
    /// How many things changed to make the folder what this sheet shows; `None` when that is not known.
    pub changes: Option<u64>,
}

impl Sheet {
    /// `Today, 2:00 PM`, or `Mar 2 to Mar 4` for several backups.
    pub fn title(&self, now: Time) -> String {
        if self.archives.len() == 1 {
            return words::moment(self.newest, now);
        }
        let (from, to) = (words::day(self.oldest, now), words::day(self.newest, now));
        if from == to {
            let (from, to) = (
                words::clock_time(self.oldest),
                words::clock_time(self.newest),
            );
            fl!(
                "sheet-span",
                from = format!("{}, {from}", words::day(self.newest, now)),
                to = to
            )
        } else {
            fl!("sheet-span", from = from, to = to)
        }
    }

    /// Beside the line: the day, or the time for the last two days.
    pub fn label(&self, now: Time) -> String {
        if words::days_ago(self.newest, now) <= 1 {
            words::moment(self.newest, now)
        } else {
            words::day(self.newest, now)
        }
    }

    pub fn holds(&self, archive: ArchiveId) -> bool {
        self.archives.contains(&archive)
    }
}

/// `archives` newest first, with the marks of the folder. A new sheet starts below each backup that changed the folder,
/// so one sheet further is where Earlier leads. Backups that are not read are left out.
pub fn sheets(archives: &[Archive], marks: &[Mark]) -> Vec<Sheet> {
    let changes: HashMap<ArchiveId, Changes> =
        marks.iter().map(|m| (m.archive, m.changes)).collect();
    let mut sheets: Vec<Sheet> = Vec::new();
    let mut open = false;
    for archive in archives {
        if archive.state != ArchiveState::Ready {
            // What changed in it is not known, so what is below may be different.
            open &= archive.state == ArchiveState::Failed;
            continue;
        }
        let change = changes
            .get(&archive.id)
            .copied()
            .unwrap_or(Changes::Unknown);
        match sheets.last_mut().filter(|_| open) {
            Some(sheet) => {
                sheet.archives.push(archive.id);
                sheet.oldest = archive.time;
            }
            None => sheets.push(Sheet {
                archives: vec![archive.id],
                newest: archive.time,
                oldest: archive.time,
                changes: None,
            }),
        }
        open = !change.any();
        if let (
            Changes::Counted {
                added,
                changed,
                deleted,
                folders,
            },
            Some(sheet),
        ) = (change, sheets.last_mut())
            && change.any()
        {
            sheet.changes = Some(
                [added, changed, deleted, folders]
                    .into_iter()
                    .map(u64::from)
                    .sum(),
            );
        }
    }
    sheets
}
