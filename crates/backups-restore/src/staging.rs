//! Private folders that files are extracted into, on the disk where they are going. A note in the app's own folder
//! says where each one is, so that one left by a crash can be found and removed.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fsat::file_system;
use crate::trash::open_up;

const PREFIX: &str = ".backups-restore-";
/// The file in a staging folder that holds its id: proof that this app made it.
const MARKER: &str = ".backups-restore";
const NOTE: &str = "staging-";

pub struct Staging {
    dir: PathBuf,
    note: PathBuf,
    /// Held while the folder is in use.
    _lock: File,
}

fn lock(file: &File) -> bool {
    // SAFETY: the descriptor is open for as long as `file` lives.
    unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) == 0 }
}

fn new_id() -> String {
    static COUNT: AtomicU32 = AtomicU32::new(0);
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    format!(
        "{:x}-{:x}-{:x}",
        now.as_nanos(),
        std::process::id(),
        COUNT.fetch_add(1, Ordering::Relaxed)
    )
}

impl Staging {
    /// Makes a staging folder in `parent`, with its note in `state`.
    pub fn create(state: &Path, parent: &Path) -> io::Result<Staging> {
        DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(state)?;
        let id = new_id();
        let dir = parent.join(format!("{PREFIX}{id}"));
        let note = state.join(format!("{NOTE}{id}"));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&note)?;
        lock(&file);
        // The note comes first: there is never a folder that no note knows of.
        file.write_all(&note_text(&dir, file_system(parent)?))?;
        file.sync_all()?;
        let staging = Staging {
            dir,
            note,
            _lock: file,
        };
        let made = DirBuilder::new()
            .mode(0o700)
            .create(&staging.dir)
            .and_then(|()| fs::write(staging.dir.join(MARKER), &id))
            .and_then(|()| DirBuilder::new().mode(0o700).create(staging.files()));
        match made {
            Ok(()) => Ok(staging),
            Err(e) => {
                let _ = staging.remove();
                Err(e)
            }
        }
    }

    /// The empty folder to extract into.
    pub fn files(&self) -> PathBuf {
        self.dir.join("files")
    }

    /// Removes the folder with what is left in it, which is only ever what came out of a backup.
    pub fn remove(self) -> io::Result<()> {
        remove(&self.dir, &self.note)
    }
}

/// A note holds where the folder is and which file system that was on.
fn note_text(dir: &Path, file_system: u64) -> Vec<u8> {
    let mut text = dir.as_os_str().as_bytes().to_vec();
    text.push(0);
    text.extend_from_slice(file_system.to_string().as_bytes());
    text
}

fn read_note(text: &[u8]) -> Option<(PathBuf, u64)> {
    let end = text.iter().position(|b| *b == 0)?;
    let file_system = std::str::from_utf8(&text[end + 1..]).ok()?.parse().ok()?;
    let dir = PathBuf::from(OsString::from_vec(text[..end].to_vec()));
    Some((dir, file_system))
}

fn remove(dir: &Path, note: &Path) -> io::Result<()> {
    match open_up(dir).and_then(|()| fs::remove_dir_all(dir)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => fs::remove_file(note),
    }
}

/// Removes the staging folders that no running restore holds. A folder goes only with its marker in it.
pub fn clean_up(state: &Path) -> usize {
    let Ok(entries) = fs::read_dir(state) else {
        return 0;
    };
    let mut removed = 0;
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(id) = name.to_str().and_then(|n| n.strip_prefix(NOTE)) else {
            continue;
        };
        let note = entry.path();
        let Ok(file) = File::open(&note) else {
            continue;
        };
        if !lock(&file) {
            continue;
        }
        let Ok(text) = fs::read(&note) else { continue };
        // A note cut off while it was written: its folder was never made.
        let Some((dir, on)) = read_note(&text) else {
            let _ = fs::remove_file(&note);
            continue;
        };
        let ours = dir
            .file_name()
            .is_some_and(|n| n.as_bytes() == format!("{PREFIX}{id}").as_bytes());
        match fs::symlink_metadata(&dir) {
            // Gone already, or never made. Where the disk it was on is not there, the note waits for it.
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let same_disk = dir
                    .parent()
                    .is_some_and(|p| file_system(p).is_ok_and(|now| now == on));
                if same_disk {
                    let _ = fs::remove_file(&note);
                }
            }
            Ok(m) if ours && m.is_dir() => {
                if fs::read(dir.join(MARKER)).is_ok_and(|t| t == id.as_bytes()) {
                    if remove(&dir, &note).is_ok() {
                        removed += 1;
                    }
                } else if fs::remove_dir(&dir).is_ok() {
                    // Stopped between making the folder and marking it: empty.
                    let _ = fs::remove_file(&note);
                    removed += 1;
                }
            }
            _ => {}
        }
    }
    removed
}
