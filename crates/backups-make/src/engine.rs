//! `Engine` on borg.

#![allow(clippy::disallowed_types)]

use std::ffi::OsString;
use std::sync::Arc;
use std::time::Duration;

use backups_core::{
    ArchiveInfo, BackupPath, Doomed, Error, NewArchive, PassphraseSource, Result, RunLock, Stop,
    Write, WriteEvent, Writer, Wrote,
};
use backups_plan::{Folders, Mounts, Place, Tested};

use crate::restore_test::restore_test;
use crate::{Check, Engine, Job, Prepared};

/// What borg says when a round of checking the repository is through.
const THROUGH: &str = "finished segment check at segment";

pub struct Borg {
    folders: Folders,
    secrets: Arc<dyn PassphraseSource>,
    lock: RunLock,
    env: Vec<(OsString, OsString)>,
    mounts: Option<Mounts>,
    patience: Option<Duration>,
    open: Open,
}

/// The repository that `prepare` opened.
enum Open {
    Not,
    /// Another repository than the set's is at the place: nothing is written to it.
    NotOurs,
    Ours(Box<Writer>, backups_core::Location),
}

impl Borg {
    pub fn new(folders: Folders, secrets: Arc<dyn PassphraseSource>, lock: RunLock) -> Borg {
        Borg {
            folders,
            secrets,
            lock,
            env: Vec::new(),
            mounts: None,
            patience: None,
            open: Open::Not,
        }
    }

    /// Sets variables on top of the environment for borg. For tests: HOME and `BORG_BASE_DIR` below a temporary folder
    /// keep borg away from the user's own.
    pub fn with_env(mut self, env: Vec<(OsString, OsString)>) -> Borg {
        self.env = env;
        self
    }

    /// Takes `mounts` for what is mounted. For tests.
    pub fn with_mounts(mut self, mounts: Mounts) -> Borg {
        self.mounts = Some(mounts);
        self
    }

    /// How long another program that has the repository is waited for. For tests.
    pub fn with_patience(mut self, patience: Duration) -> Borg {
        self.patience = Some(patience);
        self
    }

    fn writer(&mut self) -> Result<&mut Writer> {
        match &mut self.open {
            Open::Ours(writer, _) => Ok(writer),
            Open::NotOurs => Err(Error::NotTrusted {
                detail: "another repository is at this place".into(),
            }),
            Open::Not => Err(Error::NotThere),
        }
    }

    fn write(&mut self, write: Write, stop: &Stop) -> Result<Wrote> {
        self.writer()?.run(&write, stop, &mut |_| {})
    }

    /// Whether the place is on its disk. An empty mount point is a folder like any other, and a repository made there
    /// would be on the computer's own disk.
    fn is_there(&self, place: &Place, location: &backups_core::Location) -> bool {
        match &self.mounts {
            Some(mounts) => place.is_there(location, mounts),
            None => place.is_there(location, &Mounts::read()),
        }
    }
}

impl Engine for Borg {
    fn prepare(&mut self, job: &Job, export_key: bool, stop: &Stop) -> Result<Prepared> {
        self.open = Open::Not;
        let location = job.location.clone();
        let mut writer = Writer::with_env(
            self.folders.app.clone(),
            location.clone(),
            self.secrets.clone(),
            self.lock.clone(),
            self.env.clone(),
        );
        if job.set.unencrypted {
            writer.allow_unencrypted();
        }
        if let Some(patience) = self.patience {
            writer.set_patience(patience);
        }
        writer.check_version()?;
        // Another repository is told by its folder, since it may not open with our passphrase.
        if let (Some(known), Some(id)) = (job.known, writer.id_in_folder())
            && *known != id
        {
            self.open = Open::NotOurs;
            return Ok(Prepared { id, key: None });
        }
        let local = !location.is_remote();
        let id = match writer.id(stop)? {
            Some(id) => id,
            None if !job.make || !self.is_there(&job.set.place, &location) => {
                return Err(Error::NotThere);
            }
            None => {
                writer.run(&Write::Init, stop, &mut |_| {})?;
                writer.id(stop)?.ok_or(Error::NotThere)?
            }
        };
        if job.known.is_some_and(|known| *known != id) {
            self.open = Open::NotOurs;
            return Ok(Prepared { id, key: None });
        }
        // Also for a repository that a run made and did not get further with.
        if local && job.known.is_none() {
            writer.run(&Write::Reserve(true), stop, &mut |_| {})?;
        }
        let key = match export_key {
            true => match writer.run(&Write::ExportKey, stop, &mut |_| {})? {
                Wrote::Key(key) => Some(key),
                _ => None,
            },
            false => None,
        };
        self.open = Open::Ours(Box::new(writer), location);
        Ok(Prepared { id, key })
    }

    fn create(
        &mut self,
        new: &NewArchive,
        stop: &Stop,
        events: &mut dyn FnMut(WriteEvent),
    ) -> Result<Wrote> {
        self.writer()?
            .run(&Write::Create(new.clone()), stop, events)
    }

    fn list(&mut self, stop: &Stop) -> Result<Vec<ArchiveInfo>> {
        self.writer()?.archives(stop)
    }

    fn remove(&mut self, doomed: Doomed, stop: &Stop) -> Result<Wrote> {
        self.write(Write::Delete(doomed), stop)
    }

    fn compact(&mut self, stop: &Stop) -> Result<()> {
        self.write(Write::Compact, stop).map(drop)
    }

    fn reserve(&mut self, keep: bool, stop: &Stop) -> Result<()> {
        // On a server there is no reserve.
        if matches!(&self.open, Open::Ours(_, location) if location.is_remote()) {
            return Ok(());
        }
        self.write(Write::Reserve(keep), stop).map(drop)
    }

    fn check(&mut self, what: Check, stop: &Stop) -> Result<bool> {
        let write = match what {
            Check::Part => Write::CheckPart,
            Check::Newest => Write::CheckNewest,
        };
        let mut through = what == Check::Newest;
        self.writer()?.run(&write, stop, &mut |event| {
            if let WriteEvent::Log(said) = event {
                // Borg puts `Remote: ` before what a server says.
                through |= said.trim_start_matches("Remote: ").starts_with(THROUGH);
            }
        })?;
        Ok(through)
    }

    fn test(&mut self, archive: &ArchiveInfo, again: &[BackupPath], stop: &Stop) -> Result<Tested> {
        self.writer()?;
        let Open::Ours(_, location) = &self.open else {
            return Err(Error::NotThere);
        };
        let location = location.clone();
        restore_test(
            &self.folders.app,
            location,
            self.secrets.clone(),
            self.env.clone(),
            archive,
            again,
            stop,
        )
    }
}
