//! What is asked for, what is planned and what happened.

use std::path::PathBuf;

use backups_core::{ArchiveId, BackupPath, ExtractProgress, Kind, Time};

/// Where restored things go.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// Beside what is there now, under a new name. Where nothing is there, under the old name.
    NextTo,
    /// Where it was.
    Original,
    /// Into this folder, under its own name.
    Folder(PathBuf),
    /// A home folder of the archive becomes another one. What is not in it goes where it was.
    Moved(Moved),
}

/// What [`Target::Moved`] does. All paths but `to` are of the archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Moved {
    /// The folder of the archive whose contents go into `to`.
    pub from: BackupPath,
    pub to: PathBuf,
    /// Left out.
    pub never: Vec<BackupPath>,
    /// Brought only where nothing is.
    pub unless_there: Vec<BackupPath>,
}

#[derive(Clone, Debug)]
pub struct Request {
    pub archive: ArchiveId,
    /// Files and folders of the archive. A path inside another one of them is left out.
    pub paths: Vec<BackupPath>,
    pub target: Target,
    /// Goes into new names, such as `Mar 8, 11 PM` in `plan (Mar 8, 11 PM).md`. The window words the date.
    pub label: String,
}

/// What to do where something is in the way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    /// Restore under a new name.
    KeepBoth,
    /// Move what is there to the Trash and put the backup in its place.
    Replace,
    Skip,
}

/// Which side was changed last.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Newer {
    Backup,
    Current,
    Neither,
}

/// What is in the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Conflict {
    /// What is there now.
    pub kind: Kind,
    pub size: u64,
    pub mtime: Time,
    pub newer: Newer,
    /// Same kind, size and time, or the same link: restoring would change nothing.
    pub same: bool,
}

/// Why something cannot be restored there.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blocked {
    /// The folder it goes into cannot be written.
    NoPermission,
    /// A file or a broken link is where a folder on the way should be.
    NoFolder,
    /// A folder is where a file or a link should go. Only with [`Target::Moved`], which takes no folder away.
    FolderThere,
    /// A name in the archive that could lead elsewhere, such as `..`.
    BadName,
}

/// One thing to put in place: a file, or a whole folder where nothing is in the way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    /// In the archive.
    pub path: BackupPath,
    pub kind: Kind,
    /// Bytes; for a folder, everything below it.
    pub size: u64,
    /// Files below a folder; 1 for anything else.
    pub files: u64,
    pub mtime: Option<Time>,
    /// Where it goes on this computer. With [`Choice::KeepBoth`] the name it gets is [`Item::new_name`].
    pub dest: PathBuf,
    /// The name beside `dest` that keeping both would use now.
    pub new_name: PathBuf,
    pub conflict: Option<Conflict>,
    pub blocked: Option<Blocked>,
    /// Matters only with a conflict.
    pub choice: Choice,
    /// The folder, with links resolved, below which nothing is followed.
    pub(crate) base: PathBuf,
    /// The permissions the archive has for the folders `dest` is in, the nearest first.
    pub(crate) folder_modes: Vec<Option<u32>>,
}

/// What a restore will do. Change the `choice` of items, then run it.
#[derive(Clone, Debug)]
pub struct Plan {
    pub archive: ArchiveId,
    pub items: Vec<Item>,
    /// Bytes free where the target is.
    pub free: u64,
    pub label: String,
    /// The plan of a large restore. It is carried out a part at a time, so that what a stop or a lost connection
    /// leaves behind is in place; and a file that would be replaced by one with the same contents stays.
    pub in_parts: bool,
    /// What a restore that was cut off is known by, so that this one can go on with it. Empty for one that never does.
    pub key: Vec<u8>,
    /// Undo takes back the last restore too, when that had the same `key`. A restore that was cut off is always gone on
    /// with.
    pub goes_on: bool,
}

impl Plan {
    /// Whether this item will be restored as things are chosen now.
    pub fn takes(item: &Item) -> bool {
        item.blocked.is_none() && (item.conflict.is_none() || item.choice != Choice::Skip)
    }

    /// Bytes to be written.
    pub fn size(&self) -> u64 {
        self.items
            .iter()
            .filter(|i| Plan::takes(i))
            .map(|i| i.size)
            .sum()
    }

    /// How many bytes are missing on the disk, if any.
    pub fn short_of_space(&self) -> Option<u64> {
        self.size().checked_sub(self.free).filter(|n| *n > 0)
    }

    pub fn conflicts(&self) -> impl Iterator<Item = &Item> {
        self.items.iter().filter(|i| i.conflict.is_some())
    }

    /// Sets the choice of every conflict where something would change.
    pub fn choose_all(&mut self, choice: Choice) {
        for item in &mut self.items {
            if item.conflict.as_ref().is_some_and(|c| !c.same) {
                item.choice = choice;
            }
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RestoreProgress {
    /// Getting the files out of the backup.
    Extracting(ExtractProgress),
    /// Putting them in place.
    Placing { done: usize, total: usize },
}

/// Why one thing was not restored. What was there before is still there, unless `Outcome::trashed` says otherwise.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    Blocked(Blocked),
    /// Not in the archive.
    Missing,
    /// Borg could not read it in full; its words.
    Extract(String),
    /// What is in the way cannot go to the Trash, so it stays.
    NoTrash(String),
    /// A link is where a folder should be.
    LinkInTheWay,
    /// Something else is there than when the plan was made.
    Changed,
    /// The disk cannot move a file into place without the risk of overwriting another, so nothing is restored to it.
    CannotMoveSafely,
    Io(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    Restored,
    /// Restored under another name, or into a folder spelled otherwise: the disk takes two names of the backup for
    /// one, as one that ignores case does. `Outcome::dest` is where it is.
    Renamed,
    /// Because the choice said so.
    Skipped,
    Failed(Failure),
    /// Canceled before its turn.
    NotDone,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Outcome {
    pub path: BackupPath,
    /// Where it is now, or would have gone.
    pub dest: PathBuf,
    /// Where what was there before went: the file in the Trash.
    pub trashed: Option<PathBuf>,
    pub done: Done,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub outcomes: Vec<Outcome>,
    pub canceled: bool,
}

/// What [`Restorer::undo`](crate::Restorer::undo) did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undone {
    /// Restored things moved to the Trash.
    pub removed: usize,
    /// Replaced things brought back from the Trash.
    pub brought_back: usize,
    /// Left in place because it was changed since it was restored.
    pub kept: Vec<PathBuf>,
    /// `LastRestore::undecided`: nothing was done about these.
    pub undecided: Vec<PathBuf>,
    /// Where something could not be moved, and why.
    pub failed: Vec<(PathBuf, String)>,
}

/// What the last restore did, for showing and undoing it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LastRestore {
    /// What was put where.
    pub placed: Vec<PathBuf>,
    /// What went to the Trash: where it was, and where it is in the Trash.
    pub trashed: Vec<(PathBuf, PathBuf)>,
    /// Folders made on the way.
    pub folders: Vec<PathBuf>,
    /// Of `placed`, what is there but no longer as it was put there.
    pub edited: Vec<PathBuf>,
    /// Where the restore was cut off and the disk is not there to tell whether something was moved: what was to be
    /// put at a path, or what was to go from it to the Trash.
    pub undecided: Vec<PathBuf>,
}
