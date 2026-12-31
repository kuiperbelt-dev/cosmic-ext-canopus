//! A stand-in for borg that keeps the repository in memory and can be told how to fail.

use std::collections::VecDeque;

use backups_core::{
    ArchiveId, ArchiveInfo, BackupPath, Doomed, Error, NewArchive, RepositoryId, Result, Secret,
    Stop, Time, WriteEvent, Wrote,
};
use backups_plan::Tested;
use chrono::NaiveDateTime;

use crate::{Check, Engine, Job, Prepared};

/// The calls of `Engine`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Prepare,
    Create,
    List,
    Remove,
    Compact,
    Reserve,
    Check,
    Test,
}

pub struct Fake {
    /// Of the repository that is at the place. `None`: there is nothing there yet.
    pub id: Option<RepositoryId>,
    pub archives: Vec<ArchiveInfo>,
    /// The server does not answer.
    pub down: bool,
    /// The host that borg records.
    pub host: String,
    /// How many files each backup reads.
    pub files: u64,
    /// Files that cannot be read.
    pub unread: Vec<BackupPath>,
    /// What the next calls of a kind fail with, one each.
    pub fail: VecDeque<(Op, Error)>,
    /// `create` ends well and leaves no archive.
    pub loses_archive: bool,
    /// `create` leaves a checkpoint, then ends as stopped.
    pub leaves_checkpoint: bool,
    /// How many files the restore test finds to differ.
    pub differ: u32,
    /// Which files these are, and the ones that the last test was to begin with.
    pub names: Vec<BackupPath>,
    pub again: Vec<BackupPath>,
    /// How many files it compares.
    pub tested: u32,
    /// Parts of checking still to come before the round is through.
    pub parts: u32,
    /// Called as `create` starts, for what happens while it runs.
    pub during_create: Option<Box<dyn FnMut()>>,
    /// Called as `list` starts.
    pub during_list: Option<Box<dyn FnMut()>>,
    /// Runs when `create` has told how far it is.
    pub after_progress: Option<Box<dyn FnMut()>>,
    /// The next `create` finds the disk full once it has read this many files.
    pub full_after: Option<u64>,
    /// Every call, in order.
    pub calls: Vec<Op>,
    /// The last archive that was asked for.
    pub asked: Option<NewArchive>,
    serial: u64,
}

impl Default for Fake {
    fn default() -> Fake {
        Fake {
            id: None,
            down: false,
            archives: Vec::new(),
            host: "laptop".into(),
            files: 1000,
            unread: Vec::new(),
            fail: VecDeque::new(),
            loses_archive: false,
            leaves_checkpoint: false,
            differ: 0,
            names: Vec::new(),
            again: Vec::new(),
            tested: 20,
            parts: 0,
            during_create: None,
            during_list: None,
            after_progress: None,
            full_after: None,
            calls: Vec::new(),
            asked: None,
            serial: 0,
        }
    }
}

/// The time in the date at the end of a name of ours.
fn time_of(name: &str) -> Time {
    name.get(name.len().saturating_sub(19)..)
        .and_then(|date| NaiveDateTime::parse_from_str(date, "%Y-%m-%dT%H:%M:%S").ok())
        .map_or_else(Time::default, |t| Time::from_secs(t.and_utc().timestamp()))
}

impl Fake {
    /// Adds an archive as some program made it.
    pub fn add(&mut self, name: &str, host: &str, time: Time) {
        self.serial += 1;
        let mut id = [0; 32];
        id[..8].copy_from_slice(&self.serial.to_le_bytes());
        self.archives.push(ArchiveInfo {
            id: ArchiveId(id),
            name: name.into(),
            host: host.into(),
            user: "ada".into(),
            time,
            end: None,
        });
    }

    pub fn names(&self) -> Vec<&str> {
        self.archives.iter().map(|a| a.name.as_str()).collect()
    }

    pub fn count(&self, op: Op) -> usize {
        self.calls.iter().filter(|c| **c == op).count()
    }

    fn call(&mut self, op: Op) -> Result<()> {
        self.calls.push(op);
        match self.fail.iter().position(|(of, _)| *of == op) {
            Some(i) => Err(self.fail.remove(i).expect("just found").1),
            None => Ok(()),
        }
    }
}

impl Engine for Fake {
    fn prepare(&mut self, job: &Job, export_key: bool, _: &Stop) -> Result<Prepared> {
        self.call(Op::Prepare)?;
        if self.down {
            return Err(Error::ServerAway {
                detail: "made up".into(),
            });
        }
        let id = match (&self.id, job.known) {
            (Some(id), _) => id.clone(),
            (None, _) if job.make => {
                let id = RepositoryId("made-up-repository".into());
                self.id = Some(id.clone());
                id
            }
            (None, _) => return Err(Error::NotThere),
        };
        // As borg: a repository without encryption has no key to give out.
        if export_key && job.set.unencrypted {
            return Err(Error::Borg {
                code: Some(2),
                message: "Key management not available for unencrypted repositories.".into(),
            });
        }
        let key = export_key.then(|| Secret::new("BORG_KEY made up"));
        Ok(Prepared { id, key })
    }

    fn create(
        &mut self,
        new: &NewArchive,
        stop: &Stop,
        events: &mut dyn FnMut(WriteEvent),
    ) -> Result<Wrote> {
        self.asked = Some(new.clone());
        self.call(Op::Create)?;
        if let Some(happens) = &mut self.during_create {
            happens();
        }
        let host = self.host.clone();
        if self.leaves_checkpoint {
            let name = format!("{}.checkpoint", new.name);
            self.add(&name, &host, time_of(&new.name));
            return Err(Error::Canceled);
        }
        if stop.asked().is_some() {
            return Err(Error::Canceled);
        }
        for path in &self.unread {
            events(WriteEvent::Unread(path.clone()));
        }
        let full = self.full_after.take();
        let files = full.unwrap_or(self.files);
        events(WriteEvent::Progress {
            files,
            bytes: files * 1000,
            new_bytes: files,
            at: None,
        });
        if let Some(happens) = &mut self.after_progress {
            happens();
        }
        if full.is_some() {
            return Err(Error::Full);
        }
        if !self.loses_archive {
            self.add(&new.name, &host, time_of(&new.name));
        }
        Ok(if self.unread.is_empty() {
            Wrote::Done
        } else {
            Wrote::Warned
        })
    }

    fn list(&mut self, _: &Stop) -> Result<Vec<ArchiveInfo>> {
        self.call(Op::List)?;
        if let Some(happens) = &mut self.during_list {
            happens();
        }
        Ok(self.archives.clone())
    }

    fn remove(&mut self, doomed: Doomed, _: &Stop) -> Result<Wrote> {
        self.call(Op::Remove)?;
        let names: Vec<&str> = doomed.names().collect();
        self.archives.retain(|a| !names.contains(&a.name.as_str()));
        Ok(Wrote::Done)
    }

    fn compact(&mut self, _: &Stop) -> Result<()> {
        self.call(Op::Compact)
    }

    fn reserve(&mut self, _: bool, _: &Stop) -> Result<()> {
        self.call(Op::Reserve)
    }

    fn check(&mut self, what: Check, _: &Stop) -> Result<bool> {
        self.call(Op::Check)?;
        if what == Check::Part && self.parts > 0 {
            self.parts -= 1;
            return Ok(false);
        }
        Ok(true)
    }

    fn test(&mut self, archive: &ArchiveInfo, again: &[BackupPath], _: &Stop) -> Result<Tested> {
        self.call(Op::Test)?;
        self.again = again.to_vec();
        Ok(Tested {
            time: archive.time,
            files: self.tested,
            differ: self.differ,
            names: self.names.clone(),
        })
    }
}
