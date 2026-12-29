//! Whole files in memory, for where they can only be had whole: from the plain `borg` command.

use std::collections::VecDeque;
use std::io::{Error as IoError, ErrorKind};
use std::sync::{Arc, Mutex, MutexGuard};

use backups_core::{ArchiveId, BackupPath, Error, Result};

use crate::cache::Data;
use crate::reading::OpenFile;

#[derive(Default)]
struct Kept {
    /// The one used last is in front.
    files: VecDeque<((ArchiveId, BackupPath), Data)>,
    bytes: u64,
}

pub(crate) struct Whole {
    largest: u64,
    kept: Mutex<Kept>,
    /// Held while a file is fetched: one borg at a time.
    fetching: Mutex<()>,
}

impl Whole {
    /// Keeps `largest` bytes at most.
    pub(crate) fn new(largest: u64) -> Whole {
        Whole {
            largest,
            kept: Mutex::default(),
            fetching: Mutex::default(),
        }
    }

    fn kept(&self) -> MutexGuard<'_, Kept> {
        self.kept.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn at_hand(&self, file: &OpenFile) -> Option<Data> {
        let mut kept = self.kept();
        let at = kept
            .files
            .iter()
            .position(|((backup, path), _)| *backup == file.backup && *path == file.path)?;
        let found = kept.files.remove(at)?;
        let data = found.1.clone();
        kept.files.push_front(found);
        Some(data)
    }

    pub(crate) fn admit(&self, file: &OpenFile) -> Result<()> {
        match file.size > self.largest {
            true => Err(Error::Io(IoError::from(ErrorKind::FileTooLarge))),
            false => Ok(()),
        }
    }

    /// The file, from `fetch` when it is not here.
    pub(crate) fn get(
        &self,
        file: &OpenFile,
        fetch: impl FnOnce() -> Result<Vec<u8>>,
    ) -> Result<Data> {
        self.admit(file)?;
        let _one = self.fetching.lock().unwrap_or_else(|e| e.into_inner());
        // Another reader may have brought it meanwhile.
        if let Some(data) = self.at_hand(file) {
            return Ok(data);
        }
        let data = Arc::new(fetch()?);
        let mut kept = self.kept();
        kept.bytes += data.len() as u64;
        kept.files
            .push_front(((file.backup, file.path.clone()), data.clone()));
        while kept.bytes > self.largest
            && let Some((_, old)) = kept.files.pop_back()
        {
            kept.bytes -= old.len() as u64;
        }
        Ok(data)
    }
}
