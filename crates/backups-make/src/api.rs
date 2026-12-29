//! What the runner asks of borg.

use backups_core::{
    ArchiveInfo, BackupPath, Doomed, Location, NewArchive, RepositoryId, Result, Secret, Stop,
    WriteEvent, Wrote,
};
use backups_plan::{Set, Tested};

/// The repository a run is for.
#[derive(Clone, Copy, Debug)]
pub struct Job<'a> {
    pub set: &'a Set,
    /// Where it is now: a disk may be mounted anywhere.
    pub location: &'a Location,
    /// The id of the repository that the set's backups are in. `None` while the repository is new.
    pub known: Option<&'a RepositoryId>,
    /// Whether the repository may be made: there was none yet, and the place is where the user chose it to be.
    pub make: bool,
}

#[derive(Debug)]
pub struct Prepared {
    pub id: RepositoryId,
    /// The exported key, when it was asked for.
    pub key: Option<Secret>,
}

/// A part of checking the repository.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Check {
    /// Ten minutes of `--repository-only`, where the last part ended.
    Part,
    /// The newest file list.
    Newest,
}

pub trait Engine {
    /// Opens the repository. Makes it only when `job.make` says so and the place is empty. Writes nothing to a
    /// repository with another id than `known`: the id is in the answer and the caller compares it.
    fn prepare(&mut self, job: &Job, export_key: bool, stop: &Stop) -> Result<Prepared>;

    /// `Err(Error::Canceled)` when it was stopped.
    fn create(
        &mut self,
        new: &NewArchive,
        stop: &Stop,
        events: &mut dyn FnMut(WriteEvent),
    ) -> Result<Wrote>;

    /// Everything in the repository, checkpoints included.
    fn list(&mut self, stop: &Stop) -> Result<Vec<ArchiveInfo>>;

    fn remove(&mut self, doomed: Doomed, stop: &Stop) -> Result<Wrote>;

    fn compact(&mut self, stop: &Stop) -> Result<()>;

    /// Takes or gives up the room kept free on a local disk.
    fn reserve(&mut self, keep: bool, stop: &Stop) -> Result<()>;

    /// Whether the round of checking is through, for `Check::Part`. Damage is `Err(Error::Damaged)`.
    fn check(&mut self, what: Check, stop: &Stop) -> Result<bool>;

    /// The restore test on one backup. The files `again` are among the tested ones if they can be compared.
    fn test(&mut self, archive: &ArchiveInfo, again: &[BackupPath], stop: &Stop) -> Result<Tested>;
}
