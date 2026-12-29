//! `unread.json`: the files the last backup could not read. The runner writes it.

use std::io;

use backups_core::BackupPath;
use serde::{Deserialize, Serialize};

use crate::{StateDir, write_private};

const NAME: &str = "unread.json";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Unread {
    /// The first thousand of them, as borg tells them: with a `?` for each byte that is not text.
    pub paths: Vec<BackupPath>,
    /// How many there were.
    pub total: u64,
}

impl Unread {
    /// How many names are kept.
    pub const NAMES: usize = 1000;

    /// Empty when there is no file.
    pub fn load(state: &StateDir) -> io::Result<Unread> {
        let text = match std::fs::read(state.0.join(NAME)) {
            Ok(text) => text,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Unread::default()),
            Err(e) => return Err(e),
        };
        let file: File = serde_json::from_slice(&text)?;
        Ok(Unread {
            paths: file.paths.into_iter().map(BackupPath::new).collect(),
            total: file.total,
        })
    }

    /// Writes aside and renames, readable by the user only.
    pub fn save(&self, state: &StateDir) -> io::Result<()> {
        let file = File {
            paths: self.paths.iter().map(|p| p.as_bytes().to_vec()).collect(),
            total: self.total,
        };
        write_private(&state.0.join(NAME), &serde_json::to_vec(&file)?)
    }
}

/// The names as numbers, for any byte that may be in one.
#[derive(Serialize, Deserialize)]
struct File {
    paths: Vec<Vec<u8>>,
    total: u64,
}
