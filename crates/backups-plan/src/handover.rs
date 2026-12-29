//! Looks at the settings of a program that also makes backups, without ever writing them.

use backups_core::Location;
use backups_import::{Homes, ImportError, Schedule, Source, read};

/// The schedules that are on for profiles that back up to `location`.
pub fn their_schedules(
    source: &Source,
    location: &Location,
    homes: &Homes,
) -> Result<Vec<Schedule>, ImportError> {
    let profiles = read(source, homes)?.profiles.into_iter();
    Ok(profiles
        .filter(|p| p.location.as_ref().is_some_and(|l| l.same_place(location)))
        .map(|p| p.schedule)
        .filter(|s| *s != Schedule::Off)
        .collect())
}

/// Whether the other program's schedule is on for a profile that backs up to `location`.
pub fn other_writes(
    source: &Source,
    location: &Location,
    homes: &Homes,
) -> Result<bool, ImportError> {
    Ok(!their_schedules(source, location, homes)?.is_empty())
}
