//! The list as a backup has it.

use backups_core::{ArchiveId, BackupPath, Cancel, Index, Result, Search, SeriesId, Session};

use super::{APP_LIST, AppList, read};

/// No list is near this size.
const LIMIT: u64 = 16 * 1024 * 1024;

/// The list in the backup `archive` of the series, whoever's home it is in. `None` when the backup has none, or one
/// that cannot be read.
pub fn in_backup(
    session: &Session,
    index: &Index,
    series: SeriesId,
    archive: ArchiveId,
    cancel: &Cancel,
) -> Result<Option<AppList>> {
    let found = index.search(&Search {
        text: APP_LIST.into(),
        series,
        folder: BackupPath::root(),
        limit: 100,
    })?;
    // A home that was copied into another one brings its list along: the latest one is this computer's.
    let mut latest: Option<AppList> = None;
    for path in found.found.iter().map(|f| &f.entry.path) {
        let ours = format!("cosmic-ext-canopus/{APP_LIST}");
        if !path.as_bytes().ends_with(ours.as_bytes()) || index.entry(archive, path).is_err() {
            continue;
        }
        let mut bytes = Vec::new();
        session.read_file(archive, path, Some(LIMIT), &mut bytes, cancel)?;
        if let Ok(list) = read(&bytes)
            && latest.as_ref().is_none_or(|l| l.taken < list.taken)
        {
            latest = Some(list);
        }
    }
    Ok(latest)
}
