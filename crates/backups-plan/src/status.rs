//! `status.json`: how the backups are doing. The runner writes it, the window and the applet read it.

use std::io;
use std::path::PathBuf;
use std::time::Duration;

use backups_core::{ArchiveId, BackupPath, RunLock, Time};
use backups_import::Program;
use serde::{Deserialize, Deserializer, Serialize};

use crate::{Held, StateDir, Why, write_private};

const STATUS: &str = "status.json";

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Status {
    /// When the runner last looked.
    pub tick: Time,
    pub state: State,
    pub last_good: Option<Good>,
    /// The worst of what is wrong.
    pub trouble: Option<Trouble>,
    /// What else is wrong at the same time: one never hides another.
    pub also: Vec<Trouble>,
    pub next: Option<Time>,
    /// The last restore test.
    pub tested: Option<Tested>,
    /// When the last round of checking the repository ended.
    pub checked: Option<Time>,
    /// So long without a good backup that the schedule makes it worth telling.
    pub overdue: bool,
    /// The id of the set that all this is about, as in the settings.
    pub set: Option<String>,
    /// Chosen folders that the last backup has no files of. The last one of the backups with their files stays.
    pub missing: Vec<Missing>,
    /// Every reason why old backups stay that the rule would remove.
    #[serde(deserialize_with = "one_or_many")]
    pub held: Vec<Held>,
    /// The backups dated in the future that `Held::Clock` is about.
    pub ahead: Vec<ArchiveId>,
    /// Those of `Set::unwanted` that the repository does not have any more.
    pub deleted: Vec<ArchiveId>,
    /// When the last notification was sent.
    pub told: Option<Time>,
    /// More about the run that is under way, while `state` is `Running`.
    pub going: Going,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Going {
    /// When the run began.
    pub began: Option<Time>,
    /// Bytes read a second, of late.
    pub speed: Option<u64>,
    /// The folder that is being read, under the root without the leading slash.
    pub folder: Option<BackupPath>,
}

/// For a file that has one reason or none where there is a list now.
pub fn one_or_many<'de, D: Deserializer<'de>>(from: D) -> Result<Vec<Held>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Form {
        Many(Vec<Held>),
        One(Option<Held>),
    }
    Ok(match Form::deserialize(from)? {
        Form::Many(held) => held,
        Form::One(held) => held.into_iter().collect(),
    })
}

impl Status {
    /// Everything that is wrong, the worst first.
    pub fn troubles(&self) -> impl Iterator<Item = &Trouble> {
        self.trouble.iter().chain(&self.also)
    }

    pub fn set_troubles(&mut self, all: impl IntoIterator<Item = Trouble>) {
        let mut all = all.into_iter();
        self.trouble = all.next();
        self.also = all.collect();
    }
    /// The times of the last backups with files of folders that have none now, for `plan`.
    pub fn last_with(&self) -> Vec<Time> {
        last_with(&self.missing)
    }
}

/// As `Status::last_with`.
pub fn last_with(missing: &[Missing]) -> Vec<Time> {
    missing.iter().filter_map(|m| m.last.or(m.before)).collect()
}

/// A chosen folder that is gone or empty.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Missing {
    /// As it was chosen.
    pub folder: PathBuf,
    /// It is not there. Otherwise there is no file in it that a backup would take.
    pub gone: bool,
    /// It is where a disk belongs, inside a chosen folder, and that is not mounted.
    #[serde(default)]
    pub disk: bool,
    /// The time of the last backup that has files of it, if there is one.
    pub last: Option<Time>,
    /// Without `last`, because what was known of the folder is lost: a backup made up to then may have files of it.
    #[serde(default)]
    pub before: Option<Time>,
    pub since: Time,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum State {
    #[default]
    Idle,
    Running {
        step: Step,
        files: u64,
        new_bytes: u64,
        left: Option<Duration>,
        /// Bytes read so far.
        #[serde(default)]
        read: u64,
        /// Bytes there are to read as far as is known, 0 when it is not. While `Preparing`, what has been counted.
        #[serde(default)]
        total: u64,
    },
    Waiting(Why),
    /// Another program makes backups of the same place.
    Held(Program),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Step {
    Preparing,
    BackingUp,
    Removing,
    Freeing,
    Checking,
    Testing,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Good {
    /// When it started.
    pub time: Time,
    pub archive: ArchiveId,
    pub files: u64,
    /// Files that could not be read; their names are in `unread.json`.
    pub unread: u64,
    /// How many of those are folders: what is in them is not counted.
    #[serde(default)]
    pub unread_folders: u64,
    /// How long the backup took.
    #[serde(default)]
    pub took: Option<Duration>,
    /// The size of all files in it, and how much of it no earlier backup had.
    #[serde(default)]
    pub size: Option<(u64, u64)>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tested {
    pub time: Time,
    pub files: u32,
    /// How many differ: none is a passed test.
    pub differ: u32,
    /// Which ones. The next test begins with them.
    #[serde(default)]
    pub names: Vec<BackupPath>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Trouble {
    pub what: Problem,
    /// Since when it has been so.
    pub since: Time,
}

/// What is wrong. The text for each is in `words`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Problem {
    /// The user stopped the backup.
    Stopped,
    /// Another program holds the repository.
    Locked,
    /// A program that cannot be seen from here holds the repository, or one that crashed left its lock.
    LockUnseen,
    ServerAway {
        tries: u32,
    },
    ServerRefused,
    /// The server's host key is not known here, or has changed. SSH's words.
    ServerUnknown(String),
    /// The server lets this computer in, but not into the backups' folder. Borg's words.
    ServerFolder(String),
    ServerWithoutBorg,
    ServerBorgTooOld,
    /// The backups' files may not be read or changed.
    NoPermission,
    /// Another disk or repository is at the place.
    NotYours,
    DiskFull,
    ComputerFull,
    FolderGone(PathBuf),
    /// A folder had files and has none now.
    FolderEmpty {
        folder: PathBuf,
        /// The time of the last backup with files of it.
        last: Option<Time>,
    },
    /// The disk that belongs in this folder, inside a chosen one, is not mounted.
    DiskGone {
        folder: PathBuf,
        /// The time of the last backup with files of it.
        last: Option<Time>,
    },
    /// No chosen folder has a file to back up.
    NoFiles,
    /// The backup has under half the files of the one before. Nothing is removed until the user answers.
    FarFewer(ArchiveId),
    WrongPassphrase,
    /// Borg's words. They may hold paths.
    Damaged(String),
    TestFailed {
        differ: u32,
        files: u32,
    },
    /// The last restore test or check was then, or none was made since the first backup then, and one is long due.
    Unchecked(Time),
    /// Borg 1.4 is not installed.
    NeedsBorg,
    /// The settings cannot be used.
    Settings,
    /// Borg's words. They may hold paths.
    Failed(String),
    /// One that a newer version of the app wrote. The rest of the status is still read.
    #[serde(untagged)]
    Other(serde_json::Value),
}

/// The status in `state`. `Running` only while a run holds the lock.
pub fn read_status(state: &StateDir) -> Status {
    let mut status: Status = std::fs::read(state.0.join(STATUS))
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default();
    if matches!(status.state, State::Running { .. }) && !RunLock::held(&state.0) {
        status.state = State::Idle;
    }
    status
}

/// Writes aside and renames.
pub fn write_status(state: &StateDir, status: &Status) -> io::Result<()> {
    write_private(&state.0.join(STATUS), &serde_json::to_vec(status)?)
}

/// "Back up now": a file that the runner takes when it starts. The service is started besides.
pub fn ask_now(state: &StateDir) -> io::Result<()> {
    write_private(&state.0.join(NOW), b"")
}

/// "Stop": says that the end of the run is the user's wish, so that it is told as one. Called before the service is
/// stopped.
pub fn ask_stop(state: &StateDir) -> io::Result<()> {
    write_private(&state.0.join(STOP), b"")
}

pub const NOW: &str = "now";
pub const STOP: &str = "stop";
