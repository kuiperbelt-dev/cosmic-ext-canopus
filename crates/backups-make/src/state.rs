//! What the runner remembers between runs: `state.json` in the app's data folder, and `history.jsonl` beside the
//! status. Only the runner writes them.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};

use backups_core::{ArchiveId, RepositoryId, Time};
use backups_plan::{
    Folders, Good, Held, History, Keep, Missing, Problem, Tested, Trouble, one_or_many,
    write_private,
};
use serde::{Deserialize, Serialize};

const STATE: &str = "state.json";
const HISTORY: &str = "history.jsonl";
const MADE: &str = "made.json";
/// Lines of the history that are kept.
const RUNS: usize = 1000;

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    /// By set id as saved in the settings.
    pub sets: BTreeMap<String, SetState>,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct SetState {
    /// The repository that the backups are in.
    pub repository: Option<RepositoryId>,
    /// Host names this computer made backups under.
    pub hosts: Vec<String>,
    pub history: History,
    pub good: Option<Good>,
    pub first_good: Option<Time>,
    /// Bytes that the last good backup read; before the first, the measured size of what goes into it.
    pub read: u64,
    /// The files that go with `read`.
    pub read_files: u64,
    /// What the last run ran into, until a run is good again.
    pub trouble: Option<Trouble>,
    /// The repository is damaged: nothing is removed until a round of checking is whole from start to end.
    pub damaged: Option<Trouble>,
    /// The restore test found files that differ, until one passes.
    pub test_failed: Option<Trouble>,
    /// A backup with far fewer files, until the user answers: nothing is removed.
    pub far_fewer: Option<ArchiveId>,
    /// How many files there were before the question came up.
    pub fewer_than: u64,
    /// For each chosen folder, as it was chosen, the time of the last good backup that has files of it.
    pub folders: BTreeMap<PathBuf, Time>,
    /// The same for each folder inside a chosen one that a disk is mounted on.
    pub disks: BTreeMap<PathBuf, Time>,
    /// Chosen folders of which it is not known whether they ever had files, and since when.
    pub unsure: BTreeMap<PathBuf, Time>,
    /// Chosen folders that the last run found no files in.
    pub missing: Vec<Missing>,
    /// Backups that were made without any file. They go like checkpoints.
    pub empty: Vec<ArchiveId>,
    pub key_exported: bool,
    /// When all that was due to be removed was.
    pub removed: Option<Time>,
    /// The rule that held then.
    pub applied: Option<Keep>,
    /// Every reason why the last removal took nothing.
    #[serde(deserialize_with = "one_or_many")]
    pub held: Vec<Held>,
    /// The backups dated in the future that it found.
    pub ahead: Vec<ArchiveId>,
    /// Those of `Set::unwanted` that the repository does not have any more.
    pub deleted: Vec<ArchiveId>,
    /// Deleting failed in a way that trying again at once does not mend: not before this time.
    pub delete_after: Option<Time>,
    /// Backups the user asked for were deleted, and `compact` has not ended since.
    pub freeing: bool,
    /// The room kept free on the disk was given up, and has to be taken again.
    pub reserve_given_up: bool,
    /// Something was removed since the last `compact`.
    pub to_compact: bool,
    pub compacted: Option<Time>,
    pub tested: Option<Tested>,
    pub test_tried: Option<Time>,
    /// A round of checking is going on.
    pub checking: bool,
    /// The round began with the first part of the repository, and no damage was found since.
    pub whole: bool,
    pub checked_part: Option<Time>,
    pub checked: Option<Time>,
    /// When the runner first looked at this set.
    pub first: Option<Time>,
    /// The start of a run that has not ended. The next tick finds it when that run was cut off.
    pub running: Option<Time>,
    /// How many runs in a row were cut off.
    pub cut_off: u32,
    /// Seconds awake since the last good backup, counted in ticks.
    pub awake: i64,
    pub ticked: Option<Time>,
    /// When the disk of the repository was last there.
    pub disk_seen: Option<Time>,
    /// What was told and is told only once.
    pub told: Vec<Problem>,
    /// The start of the last run that looked at the repository.
    pub looked: Option<Time>,
    /// Git repositories inside skipped folders, as found by the last measurement.
    pub repos: Vec<PathBuf>,
    /// Folders that something in them leaves out, as found then.
    pub marked: Vec<PathBuf>,
    pub measured: Option<Time>,
}

impl State {
    /// Nothing is remembered when there is no file. Which repository is a set's is then still in `Made`.
    pub fn load(folders: &Folders) -> io::Result<State> {
        match std::fs::read(folders.app.data.join(STATE)) {
            Ok(text) => Ok(serde_json::from_slice(&text)?),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(State::default()),
            Err(e) => Err(e),
        }
    }

    pub fn save(&self, folders: &Folders) -> io::Result<()> {
        write_private(&folders.app.data.join(STATE), &serde_json::to_vec(self)?)
    }
}

/// `made.json` beside the settings: the repository of each set, by set id. Kept apart from the state, so that no second
/// repository is made when that is lost.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Made(pub BTreeMap<String, RepositoryId>);

impl Made {
    /// Empty when there is no file or it cannot be read.
    pub fn load(folders: &Folders) -> Made {
        std::fs::read(folders.config.join(MADE))
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    pub fn add(folders: &Folders, set: &str, repository: RepositoryId) -> io::Result<()> {
        let mut all = Made::load(folders);
        all.0.insert(set.into(), repository);
        write_private(&folders.config.join(MADE), &serde_json::to_vec(&all)?)
    }
}

/// `folders.json` beside `made.json`, and for the same reason: by set id, `SetState::folders` and `SetState::disks`
/// together.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Seen(pub BTreeMap<String, BTreeMap<PathBuf, Time>>);

impl Seen {
    /// Empty when there is no file or it cannot be read.
    pub fn load(folders: &Folders) -> Seen {
        Seen(backups_plan::seen(&folders.config))
    }

    pub fn note(folders: &Folders, set: &str, seen: BTreeMap<PathBuf, Time>) -> io::Result<()> {
        let mut all = Seen::load(folders);
        all.0.insert(set.into(), seen);
        write_private(
            &folders.config.join(backups_plan::SEEN),
            &serde_json::to_vec(&all)?,
        )
    }
}

/// One line of the history.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Run {
    pub start: Time,
    pub end: Time,
    pub files: u64,
    pub new_bytes: u64,
    /// `good`, or why not.
    pub code: String,
}

pub fn add_run(state: &Path, run: &Run) -> io::Result<()> {
    let file = state.join(HISTORY);
    let old = std::fs::read_to_string(&file).unwrap_or_default();
    let lines: Vec<&str> = old.lines().collect();
    let mut out = String::new();
    for line in &lines[lines.len().saturating_sub(RUNS - 1)..] {
        out.push_str(line);
        out.push('\n');
    }
    out.push_str(&serde_json::to_string(run)?);
    out.push('\n');
    write_private(&file, out.as_bytes())
}
