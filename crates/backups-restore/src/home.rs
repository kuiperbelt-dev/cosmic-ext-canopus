//! The home folder of another computer in an archive: what it held, and what of it becomes this computer's.

use std::path::PathBuf;

use backups_core::{ArchiveId, BackupPath, Entry, Error, Kind, Result};

use crate::{Listing, Moved};

/// What is never brought from the old home, below it, each with why.
const NEVER: &[(&str, &str)] = &[
    (
        ".local/share/cosmic-ext-canopus",
        "this app's data and keys on this computer",
    ),
    (
        ".config/cosmic-ext-canopus",
        "what this computer backs up, and where to",
    ),
    (
        ".local/state/cosmic-ext-canopus",
        "what this computer's backups did",
    ),
    (".cache/cosmic-ext-canopus", "built again when needed"),
    (
        ".config/cosmic/dev.kuiperbelt.Canopus",
        "this app's settings on this computer",
    ),
    (
        ".local/share/keyrings",
        "locked with the old computer's password",
    ),
    (".local/share/Trash", "thrown away already"),
    (
        ".config/systemd/user/timers.target.wants/cosmic-ext-canopus.timer",
        "whether this computer makes backups",
    ),
];

/// Brought only where this computer has nothing of the name.
const UNLESS_THERE: &[(&str, &str)] = &[(
    ".ssh/authorized_keys",
    "says who may sign in to this computer",
)];

/// A row of what the old home held.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum Group {
    /// A visible folder.
    Folder(Vec<u8>),
    /// The visible files that are in no folder.
    Files,
    /// Everything hidden.
    Settings,
}

impl Group {
    /// The group of a top entry of a home.
    fn of(name: &[u8], folder: bool) -> Group {
        if name.first() == Some(&b'.') {
            Group::Settings
        } else if folder {
            Group::Folder(name.to_vec())
        } else {
            Group::Files
        }
    }
}

/// One home folder of an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OldHome {
    pub path: BackupPath,
    /// What it held by group, with the bytes of each. Folders first, then the loose files, then the settings.
    pub groups: Vec<(Group, u64)>,
    /// The top entries, each with its group.
    pub entries: Vec<(BackupPath, Group)>,
}

impl OldHome {
    /// The group of a path below this home.
    pub fn group_of(&self, path: &BackupPath) -> Option<&Group> {
        self.entries
            .iter()
            .find(|(top, _)| path.is_in(top))
            .map(|(_, group)| group)
    }
}

/// How `home` of an archive becomes the folder `to`.
pub fn moved(home: &BackupPath, to: PathBuf) -> Moved {
    let below = |list: &[(&str, &str)]| {
        list.iter()
            .map(|(path, _)| BackupPath::new([home.as_bytes(), b"/", path.as_bytes()].concat()))
            .collect()
    };
    Moved {
        from: home.clone(),
        to,
        never: below(NEVER),
        unless_there: below(UNLESS_THERE),
    }
}

fn there<T>(result: Result<T>) -> Result<Option<T>> {
    match result {
        Ok(found) => Ok(Some(found)),
        Err(Error::NoSuchPath) => Ok(None),
        Err(e) => Err(e),
    }
}

fn read(listing: &dyn Listing, archive: ArchiveId, path: BackupPath) -> Result<Option<OldHome>> {
    let mut left_out: Vec<Entry> = Vec::new();
    for path in moved(&path, PathBuf::new()).never {
        left_out.extend(there(listing.entry(archive, &path))?);
    }
    let mut groups: Vec<(Group, u64)> = Vec::new();
    let mut entries = Vec::new();
    for entry in listing.list(archive, &path)? {
        let folder = entry.kind == Kind::Folder;
        let group = Group::of(entry.name(), folder);
        let inside = left_out.iter().filter(|out| out.path.is_in(&entry.path));
        let (size, files) = inside.fold((0, 0), |(size, files), out| {
            let one = u64::from(out.kind != Kind::Folder);
            (size + out.size, files + out.files + one)
        });
        let size = entry.size.saturating_sub(size);
        let all = if folder { entry.files } else { 1 };
        // A folder that only holds what is left out is nothing to bring.
        if files > 0 && all <= files {
            continue;
        }
        entries.push((entry.path, group.clone()));
        match groups.iter_mut().find(|(g, _)| *g == group) {
            Some(row) => row.1 += size,
            None => groups.push((group, size)),
        }
    }
    groups.sort_by_key(|(group, _)| match group {
        Group::Folder(_) => 0,
        Group::Files => 1,
        Group::Settings => 2,
    });
    Ok((!entries.is_empty()).then_some(OldHome {
        path,
        groups,
        entries,
    }))
}

/// The homes at a folder below `/home`: itself, or those a level deeper, as in `/home/company/ada`. Such a folder is only
/// the way to them, with nothing hidden of its own, and they have what every home has.
fn homes_at(listing: &dyn Listing, archive: ArchiveId, at: Entry) -> Result<Vec<BackupPath>> {
    let inside = listing.list(archive, &at.path)?;
    let mut deeper = Vec::new();
    if at.mtime.is_none() && inside.iter().all(|e| !e.name().starts_with(b".")) {
        for entry in inside.into_iter().filter(|e| e.kind == Kind::Folder) {
            let data = entry.path.join(b".local").join(b"share");
            if there(listing.entry(archive, &data))?.is_some() {
                deeper.push(entry.path);
            }
        }
    }
    Ok(match deeper.is_empty() {
        true => vec![at.path],
        false => deeper,
    })
}

/// The home folders in an archive that hold something to bring.
pub fn homes(listing: &dyn Listing, archive: ArchiveId) -> Result<Vec<OldHome>> {
    let mut found = Vec::new();
    for above in ["home", "var/home"] {
        for entry in there(listing.list(archive, &BackupPath::from(above)))?.unwrap_or_default() {
            if entry.kind == Kind::Folder {
                for home in homes_at(listing, archive, entry)? {
                    found.extend(read(listing, archive, home)?);
                }
            }
        }
    }
    Ok(found)
}
