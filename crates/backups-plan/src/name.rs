//! Our archive names: `Backups-<computer>-<set id>-2027-03-10T14:00:05`, the time in UTC.

use backups_core::{ArchiveInfo, Time};
use chrono::DateTime;

use crate::{Set, SetId};

const DATE: &str = "%Y-%m-%dT%H:%M:%S";
/// The form of the date: a digit where there is a `0`.
const FORM: &[u8] = b"0000-00-00T00:00:00";

fn start_on(set: &Set, host: &str, id: &SetId) -> String {
    format!("{}-{host}-{}-", set.prefix, id.0)
}

/// The name of a new archive of `set` made at `time`.
pub fn archive_name(set: &Set, time: Time) -> String {
    let date = DateTime::from_timestamp(time.secs(), 0).unwrap_or_default();
    format!("{}{}", our_start(set), date.format(DATE))
}

/// How the names of the set's archives on this computer start, up to the date.
pub fn our_start(set: &Set) -> String {
    start_on(set, set.hosts.last().map_or("", String::as_str), &set.id)
}

/// Whether the archive is a full backup of this set: prefix, computer, set id, the whole date and the host all match.
pub fn is_ours(set: &Set, archive: &ArchiveInfo) -> bool {
    set.hosts.contains(&archive.host) && ours(set, &archive.host, &archive.name)
}

fn ours(set: &Set, host: &str, name: &str) -> bool {
    let mut ids = std::iter::once(&set.id).chain(&set.former);
    let date = ids.find_map(|id| name.strip_prefix(&start_on(set, host, id)));
    date.is_some_and(|date| {
        date.len() == FORM.len()
            && date.bytes().zip(FORM).all(|(b, f)| match f {
                b'0' => b.is_ascii_digit(),
                f => b == *f,
            })
    })
}

/// The set whose full backup is named so, for backups of a set whose settings are lost.
pub fn set_of(name: &str) -> Option<SetId> {
    let ours = ["Backups-", "_Backups-"]
        .iter()
        .any(|p| name.starts_with(p));
    let split = name.len().checked_sub(FORM.len())?;
    let date = name.as_bytes().get(split..)?;
    let dated = date.iter().zip(FORM).all(|(b, f)| {
        if *f == b'0' {
            b.is_ascii_digit()
        } else {
            b == f
        }
    });
    if !ours || !dated {
        return None;
    }
    let id = name.get(..split)?.strip_suffix('-')?.rsplit_once('-')?.1;
    (id.len() == 8).then(|| SetId(id.to_string()))
}

/// Whether the archive is a checkpoint that a stopped backup of this set left.
pub fn is_our_checkpoint(set: &Set, archive: &ArchiveInfo) -> bool {
    archive
        .name
        .rsplit_once(".checkpoint")
        .is_some_and(|(name, end)| {
            let numbered = end
                .strip_prefix('.')
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
            (end.is_empty() || numbered)
                && set.hosts.contains(&archive.host)
                && ours(set, &archive.host, name)
        })
}
