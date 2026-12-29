//! What the index and the session hand out.

use std::fmt;
use std::str::FromStr;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use crate::BackupPath;

/// A point in time, in nanoseconds since 1970 UTC. Borg stores file times this exactly.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub struct Time(pub i64);

impl Time {
    pub fn from_secs(secs: i64) -> Self {
        Time(secs.saturating_mul(1_000_000_000))
    }

    /// Whole seconds, rounded down.
    pub fn secs(self) -> i64 {
        self.0.div_euclid(1_000_000_000)
    }

    /// Whole microseconds, rounded down: what `borg list` prints, and what two times are compared by.
    pub fn micros(self) -> i64 {
        self.0.div_euclid(1000)
    }

    pub fn to_system_time(self) -> SystemTime {
        let d = Duration::from_nanos(self.0.unsigned_abs());
        if self.0 >= 0 {
            UNIX_EPOCH + d
        } else {
            UNIX_EPOCH - d
        }
    }
}

/// Borg's id of an archive. Stays the same until the archive is deleted, renamed or recreated.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct ArchiveId(pub [u8; 32]);

impl fmt::Display for ArchiveId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|b| write!(f, "{b:02x}"))
    }
}

impl fmt::Debug for ArchiveId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(
            f,
            "ArchiveId({:02x}{:02x}{:02x}{:02x})",
            self.0[0], self.0[1], self.0[2], self.0[3]
        )
    }
}

impl FromStr for ArchiveId {
    type Err = ();
    fn from_str(s: &str) -> Result<Self, ()> {
        if s.len() != 64 || !s.is_ascii() {
            return Err(());
        }
        let mut id = [0; 32];
        for (i, b) in id.iter_mut().enumerate() {
            *b = u8::from_str_radix(&s[2 * i..2 * i + 2], 16).map_err(|_| ())?;
        }
        Ok(ArchiveId(id))
    }
}

impl Serialize for ArchiveId {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_str(self)
    }
}

impl<'de> Deserialize<'de> for ArchiveId {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let text = String::deserialize(d)?;
        text.parse()
            .map_err(|()| serde::de::Error::custom("not an archive id"))
    }
}

/// An archive as the repository lists it, checkpoints included.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveInfo {
    pub id: ArchiveId,
    pub name: String,
    pub host: String,
    pub user: String,
    /// When the backup started.
    pub time: Time,
    /// When it ended, where the listing says so.
    pub end: Option<Time>,
}

/// Borg's id of a repository, in hex.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepositoryId(pub String);

/// Archives that follow each other: the same computer and the same name apart from its date. Two computers, or two
/// Vorta profiles, in one repository are two series. Versions and changes are always within one series.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct SeriesId(pub i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Series {
    pub id: SeriesId,
    /// The common part of the archive names, such as `thinkpad-home`.
    pub label: String,
    pub host: String,
    /// How many archives it has.
    pub archives: usize,
    pub newest: Time,
}

/// One backup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Archive {
    pub id: ArchiveId,
    pub name: String,
    pub series: SeriesId,
    /// When the backup started.
    pub time: Time,
    pub host: String,
    pub user: String,
    pub state: ArchiveState,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveState {
    /// In the repository, not in the index yet. Listings of it return `NoSuchArchive`.
    Waiting,
    /// Can be browsed.
    Ready,
    /// Borg could not read it. It is tried again on the next update.
    Failed,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Folder,
    File,
    Symlink,
    /// A pipe, socket or device.
    Other,
}

/// One file or folder as it was in one archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    pub path: BackupPath,
    pub kind: Kind,
    /// Bytes in a file. For a folder, all files below it, where a hard-linked file counts once per name.
    pub size: u64,
    /// Files and links below a folder; 0 for anything else.
    pub files: u64,
    /// `None` for a folder that is only the way to what was backed up, such as `home` when `/home/ada` was.
    pub mtime: Option<Time>,
    /// Permission bits and file type, as in `stat`.
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub user: String,
    pub group: String,
    /// What a symlink points to, as stored.
    pub target: Option<BackupTarget>,
    /// One of several names of the same file.
    pub hard_link: bool,
}

/// What a symlink points to: bytes, not cleaned up in any way.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackupTarget(pub Vec<u8>);

impl Entry {
    /// The last part of the path.
    pub fn name(&self) -> &[u8] {
        self.path.name()
    }
}

/// What changed below a folder in one archive, compared with the archive before it in the series: one mark of the
/// timeline. Files, links and other non-folders are counted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Mark {
    pub archive: ArchiveId,
    pub time: Time,
    pub changes: Changes,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Changes {
    /// The oldest archive: there is nothing to compare it with.
    Oldest,
    /// This archive or the one before it is not in the index yet.
    Unknown,
    /// All zero when nothing changed below the folder.
    Counted {
        added: u32,
        changed: u32,
        deleted: u32,
        /// Folders that came, went, or got other permissions. A folder whose only change is its own time does not
        /// count.
        folders: u32,
    },
}

impl Changes {
    /// Whether Earlier and Later stop here.
    pub fn any(self) -> bool {
        match self {
            Changes::Oldest => true,
            Changes::Unknown => false,
            Changes::Counted {
                added,
                changed,
                deleted,
                folders,
            } => added + changed + deleted + folders > 0,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Direction {
    Earlier,
    Later,
}

/// One version of a file or folder: the same in every archive from `first` to `last`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Version {
    pub entry: Entry,
    /// The oldest archive that has it.
    pub first: ArchiveId,
    pub first_time: Time,
    /// The newest archive that has it. Read its contents from this one.
    pub last: ArchiveId,
    pub last_time: Time,
    /// How many archives have it.
    pub archives: u32,
    /// Whether the contents are the same as in the version before (older than) this one, so that only the time or the
    /// permissions differ. `None` when there is none, or when it is not known.
    pub same_contents: Option<bool>,
}

/// All versions of one path in a series.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Versions {
    /// Newest first.
    pub versions: Vec<Version>,
    /// False while older archives are still to be indexed, so the first version may be older than it looks.
    pub complete: bool,
}

/// One step in the life of a path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LifeEvent {
    /// The archive in which this shows for the first time.
    pub archive: ArchiveId,
    pub time: Time,
    pub what: LifeChange,
    /// How it was from then on; for `Deleted`, how it last was.
    pub entry: Entry,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LifeChange {
    /// There in the oldest archive, so when it came is not known.
    AlreadyThere,
    /// Not in the archive before, for the first time or again.
    Added,
    /// Other contents, or a link to another place.
    Changed,
    /// The same contents with another time.
    Touched,
    /// The same contents with other permissions or another owner.
    Permissions,
    /// Another kind of thing under the same name, such as a folder where a file was.
    Replaced,
    /// Gone from this archive on.
    Deleted,
}

/// The life of one path through a series.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Life {
    /// Oldest first. Empty when no indexed archive has the path.
    pub events: Vec<LifeEvent>,
    /// False while older archives are still to be indexed.
    pub complete: bool,
}

#[derive(Clone, Debug)]
pub struct Search {
    /// Every word must be somewhere in the file name, in any order. Upper and lower case are the same.
    pub text: String,
    pub series: SeriesId,
    /// Only below this folder.
    pub folder: BackupPath,
    pub limit: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    /// As it was in the newest archive that has it.
    pub entry: Entry,
    pub last: ArchiveId,
    pub last_time: Time,
    /// Not in the newest indexed archive any more.
    pub deleted: bool,
    /// How many versions there are.
    pub versions: u32,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SearchResults {
    /// What is still there first, then by path.
    pub found: Vec<Found>,
    /// There are more than `limit`.
    pub more: bool,
}

/// What [`Session::update`](crate::Session::update) is doing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Progress {
    /// Another program holds the repository; trying again until it is free.
    WaitingForLock { since: SystemTime },
    /// The list of archives is up to date in the index. `waiting` archives are still to be read.
    Listed { archives: usize, waiting: usize },
    /// Reading an archive: `done` of `total` pieces of its file list.
    Reading {
        archive: ArchiveId,
        done: u64,
        total: u64,
    },
    /// This archive can be browsed now. `waiting` are left.
    Ready { archive: ArchiveId, waiting: usize },
    /// This archive could not be read and was left out.
    Failed {
        archive: ArchiveId,
        code: &'static str,
    },
}

/// What an update did.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Updated {
    pub indexed: usize,
    /// Archives gone from the repository and now from the index.
    pub removed: usize,
    pub failed: usize,
    /// Still to be read, when the update was limited.
    pub waiting: usize,
}

/// How an extract is going.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ExtractProgress {
    WaitingForLock {
        since: SystemTime,
    },
    /// Of the files asked for. The totals come from the index.
    Files {
        done: u64,
        total: u64,
        bytes: u64,
        total_bytes: u64,
    },
}

/// What was extracted.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Extracted {
    pub files: u64,
    pub bytes: u64,
    /// Paths asked for that are not in the archive.
    pub missing: Vec<BackupPath>,
    /// What could not be written in full. Do not restore these.
    pub failed: Vec<NotExtracted>,
}

/// Something that could not be extracted as it is in the backup.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NotExtracted {
    pub path: BackupPath,
    /// The reason in the words of borg or the system.
    pub why: String,
    /// Whether something of it is in the staging folder, at `path`: a file, link or folder without all of its
    /// permissions, times or attributes. Remove that by its name and nothing else. When this is false, `path` may still
    /// lead to a file on a disk that ignores case, and that file is another one, extracted as it should be.
    pub left: bool,
}
