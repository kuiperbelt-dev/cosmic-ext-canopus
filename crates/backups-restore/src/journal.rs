//! What the last restore did, a line at a time. Before something moves, a line says what is about to happen and is
//! synced; after the move another says that it did, or that it did not. After a crash or a power loss, a line
//! without its second one is decided by what is on the disk, and stays open while that disk is away.

use std::ffi::OsString;
use std::fs::{self, DirBuilder, File, OpenOptions};
use std::io::{self, Read, Seek, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::LastRestore;
use crate::fsat::{file_system, saw, sync_file, sync_folder};

const NAME: &str = "last-restore";

/// How something was when it was put in place: the number of files and folders in it, the bytes in them, and the
/// newest time of change.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Stamp {
    count: u64,
    bytes: u64,
    newest: (i64, i64),
}

impl Stamp {
    pub fn of(path: &Path) -> io::Result<Stamp> {
        let m = fs::symlink_metadata(path)?;
        let mut stamp = Stamp {
            count: 1,
            bytes: if m.is_dir() { 0 } else { m.len() },
            newest: (m.mtime(), m.mtime_nsec()),
        };
        if m.is_dir() {
            // A folder that cannot be listed counts as itself.
            for entry in fs::read_dir(path).into_iter().flatten() {
                let inner = Stamp::of(&entry?.path())?;
                stamp.count += inner.count;
                stamp.bytes += inner.bytes;
                stamp.newest = stamp.newest.max(inner.newest);
            }
        }
        Ok(stamp)
    }
}

#[derive(Serialize, Deserialize)]
pub enum Line {
    /// What has inode `ino` is about to go from `from` to `to` in the Trash, on the file system `disk`.
    AboutTrash {
        from: Vec<u8>,
        to: Vec<u8>,
        ino: u64,
        stamp: Stamp,
        disk: u64,
    },
    Trashed(Vec<u8>, Vec<u8>),
    /// What was moved to the Trash is back.
    TookBack(Vec<u8>),
    /// What has inode `ino` is about to be put at `dest`, on the file system `disk`.
    AboutPlace {
        dest: Vec<u8>,
        ino: u64,
        stamp: Stamp,
        disk: u64,
    },
    Placed(Vec<u8>, Stamp),
    /// The move that was about to put something at this path, in the Trash or out of it, was not made.
    NotDone(Vec<u8>),
    Folder(Vec<u8>),
    /// The first line of a restore that can be gone on with: its key.
    Of(Vec<u8>),
    /// The restore came to its end.
    Ended,
}

pub fn bytes(path: &Path) -> Vec<u8> {
    path.as_os_str().as_bytes().to_vec()
}

fn path(bytes: &[u8]) -> PathBuf {
    PathBuf::from(OsString::from_vec(bytes.to_vec()))
}

/// The journal's file while it is this process's alone.
struct Locked(File);

impl Locked {
    /// `None` while a restore holds it.
    fn take(file: File) -> Option<Locked> {
        file.try_lock().is_ok().then_some(Locked(file))
    }
}

impl Drop for Locked {
    /// Closing the file is not enough: a program that is being started at this moment has a copy of it for a while, and
    /// with it the lock.
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

/// Written when the first thing is about to change, so that a restore that changes nothing keeps the one before.
pub struct Journal<'a> {
    state: &'a Path,
    key: &'a [u8],
    goes_on: bool,
    /// Locked while the restore runs.
    file: Option<Locked>,
}

/// Whether a restore with `key` goes on with the one that `text` is of: always when that was cut off.
fn continues(text: &[u8], key: &[u8], goes_on: bool) -> bool {
    let mut lines = lines(text);
    let same = matches!(lines.next(), Some(Line::Of(of)) if of == key);
    same && !key.is_empty() && (goes_on || !matches!(lines.last(), Some(Line::Ended)))
}

impl<'a> Journal<'a> {
    pub fn new(state: &'a Path, key: &'a [u8], goes_on: bool) -> Journal<'a> {
        Journal {
            state,
            key,
            goes_on,
            file: None,
        }
    }

    /// Says that a restore that can be gone on with is over, if it changed anything.
    pub fn end(&mut self) -> io::Result<()> {
        if self.file.is_some() && !self.key.is_empty() {
            self.add(Line::Ended)?;
        }
        Ok(())
    }

    /// Adds a line and syncs it.
    pub fn add(&mut self, line: Line) -> io::Result<()> {
        if self.file.is_none() {
            DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(self.state)?;
            // What the one before did not get to say is said before anything is added to it.
            settle(self.state)?;
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .open(self.state.join(NAME))?;
            // Emptied only once it is ours: another restore may be writing it.
            let Some(mut held) = Locked::take(file) else {
                return Err(io::Error::new(
                    io::ErrorKind::WouldBlock,
                    "another restore is running",
                ));
            };
            let file = &mut held.0;
            let mut text = Vec::new();
            file.read_to_end(&mut text)?;
            let goes_on = continues(&text, self.key, self.goes_on);
            if goes_on {
                // Ends a line that was cut off.
                file.write_all(b"\n")?;
            } else {
                file.set_len(0)?;
                file.rewind()?;
            }
            sync_folder(self.state);
            self.file = Some(held);
            if !goes_on && !self.key.is_empty() {
                self.add(Line::Of(self.key.to_vec()))?;
            }
        }
        let mut text = serde_json::to_vec(&line)?;
        text.push(b'\n');
        match &mut self.file {
            Some(Locked(file)) => {
                file.write_all(&text)?;
                saw!(
                    "journal {}",
                    String::from_utf8_lossy(&text)
                        .split(['"', ':'])
                        .nth(1)
                        .unwrap_or_default()
                );
                sync_file(file, "journal")
            }
            None => Ok(()),
        }
    }
}

pub fn forget(state: &Path) -> io::Result<()> {
    match fs::remove_file(state.join(NAME)) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Leaves in the journal only what `left` still has to be undone, so that it can be tried again. With nothing
/// left, forgets it.
pub fn keep(state: &Path, left: &LastRestore) -> io::Result<()> {
    if left.placed.is_empty() && left.trashed.is_empty() && left.undecided.is_empty() {
        return forget(state);
    }
    let text = fs::read(state.join(NAME))?;
    let mut kept = Vec::new();
    for line in lines(&text) {
        let stays = match &line {
            Line::Placed(p, _) => left.placed.contains(&path(p)),
            Line::Trashed(_, to) => left.trashed.iter().any(|(_, t)| *t == path(to)),
            Line::Folder(p) => path(p).is_dir(),
            // Where a disk is away, "about to" is all there is to go by until it is back.
            Line::AboutTrash { from, .. } => left.undecided.contains(&path(from)),
            Line::AboutPlace { dest, .. } => left.undecided.contains(&path(dest)),
            Line::NotDone(_) | Line::TookBack(_) | Line::Of(_) | Line::Ended => false,
        };
        if stays {
            serde_json::to_writer(&mut kept, &line)?;
            kept.push(b'\n');
        }
    }
    let new = state.join(format!("{NAME}.new"));
    let mut file = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&new)?;
    file.write_all(&kept)?;
    sync_file(&file, "journal")?;
    fs::rename(&new, state.join(NAME))?;
    sync_folder(state);
    Ok(())
}

fn lines(text: &[u8]) -> impl Iterator<Item = Line> + '_ {
    // A line cut off by a crash is left out.
    text.split(|b| *b == b'\n')
        .filter_map(|line| serde_json::from_slice(line).ok())
}

/// Whether what a line was about is at `at`. File systems that number files anew at each mount are matched by the
/// stamp.
fn holds(at: &Path, ino: u64, stamp: Stamp, disk: u64) -> bool {
    let Ok(m) = fs::symlink_metadata(at) else {
        return false;
    };
    (m.ino() == ino && on(at, disk)) || Stamp::of(at).is_ok_and(|now| now == stamp)
}

/// Whether the folder of `at`, or the nearest one above it that is there, is on the file system `disk`.
fn on(at: &Path, disk: u64) -> bool {
    at.ancestors()
        .skip(1)
        .find_map(|folder| file_system(folder).ok())
        == Some(disk)
}

/// What a cut-off restore left unsaid.
#[derive(Default)]
struct Open {
    /// The lines that are missing, as far as the disks show.
    missing: Vec<Line>,
    /// Where nothing can be told, because the disk is not there.
    undecided: Vec<Vec<u8>>,
}

fn unfinished(text: &[u8]) -> Open {
    // "About to" lines without a second one, and what went to the Trash and is not known to be back.
    let mut about = Vec::new();
    let mut in_trash = Vec::new();
    for line in lines(text) {
        match &line {
            Line::AboutTrash { .. } | Line::AboutPlace { .. } => about.push(line),
            Line::Trashed(_, at) | Line::Placed(at, _) | Line::NotDone(at) => {
                if let Some(n) = about.iter().position(|a| target(a) == Some(at)) {
                    let closed = about.remove(n);
                    if matches!(line, Line::Trashed(..)) {
                        in_trash.push(closed);
                    }
                }
            }
            Line::TookBack(to) => in_trash.retain(|a| target(a) != Some(to)),
            Line::Folder(_) | Line::Of(_) | Line::Ended => {}
        }
    }
    let mut open = Open::default();
    for line in about {
        match line {
            Line::AboutTrash {
                from,
                to,
                ino,
                stamp,
                disk,
            } => {
                if holds(&path(&to), ino, stamp, disk) {
                    open.missing.push(Line::Trashed(from, to));
                } else if holds(&path(&from), ino, stamp, disk) || on(&path(&from), disk) {
                    open.missing.push(Line::NotDone(to));
                } else {
                    open.undecided.push(from);
                }
            }
            Line::AboutPlace {
                dest,
                ino,
                stamp,
                disk,
            } => {
                if holds(&path(&dest), ino, stamp, disk) {
                    open.missing.push(Line::Placed(dest, stamp));
                } else if on(&path(&dest), disk) {
                    open.missing.push(Line::NotDone(dest));
                } else {
                    open.undecided.push(dest);
                }
            }
            _ => {}
        }
    }
    // Cut off between bringing a file back and saying so.
    for line in in_trash {
        if let Line::AboutTrash {
            from,
            to,
            ino,
            stamp,
            disk,
        } = line
            && on(&path(&to), disk)
            && fs::symlink_metadata(path(&to)).is_err()
            && holds(&path(&from), ino, stamp, disk)
        {
            open.missing.push(Line::TookBack(to));
        }
    }
    open
}

/// The path an "about to" line moves something to.
fn target(about: &Line) -> Option<&Vec<u8>> {
    match about {
        Line::AboutTrash { to, .. } => Some(to),
        Line::AboutPlace { dest, .. } => Some(dest),
        _ => None,
    }
}

/// Writes into the journal what a restore that was cut off did not get to write. Leaves a running restore's alone.
pub fn settle(state: &Path) -> io::Result<()> {
    let Ok(file) = OpenOptions::new()
        .read(true)
        .append(true)
        .open(state.join(NAME))
    else {
        return Ok(());
    };
    let Some(mut held) = Locked::take(file) else {
        return Ok(());
    };
    let file = &mut held.0;
    let mut text = Vec::new();
    file.read_to_end(&mut text)?;
    let missing = unfinished(&text).missing;
    if missing.is_empty() {
        return Ok(());
    }
    // The first newline ends a line that was cut off.
    let mut add = b"\n".to_vec();
    for line in missing {
        serde_json::to_writer(&mut add, &line)?;
        add.push(b'\n');
    }
    file.write_all(&add)?;
    sync_file(file, "journal")
}

pub fn read(state: &Path) -> io::Result<Option<LastRestore>> {
    let text = match fs::read(state.join(NAME)) {
        Ok(text) => text,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    let mut last = LastRestore::default();
    let mut stamps = Vec::new();
    let open = unfinished(&text);
    for p in &open.undecided {
        let p = path(p);
        if !last.undecided.contains(&p) {
            last.undecided.push(p);
        }
    }
    for line in lines(&text).chain(open.missing) {
        match line {
            Line::Placed(p, stamp) => {
                let p = path(&p);
                // A later line for the same place says how it is after more was put into it.
                match last.placed.iter().position(|q| *q == p) {
                    Some(n) => stamps[n] = stamp,
                    None => {
                        last.placed.push(p);
                        stamps.push(stamp);
                    }
                }
            }
            Line::Trashed(from, to) => {
                let pair = (path(&from), path(&to));
                if !last.trashed.contains(&pair) {
                    last.trashed.push(pair);
                }
            }
            Line::TookBack(to) => {
                let to = path(&to);
                last.trashed.retain(|(_, t)| *t != to);
            }
            Line::Folder(p) => last.folders.push(path(&p)),
            Line::AboutTrash { .. }
            | Line::AboutPlace { .. }
            | Line::NotDone(_)
            | Line::Of(_)
            | Line::Ended => {}
        }
    }
    for (p, stamp) in last.placed.iter().zip(stamps) {
        if Stamp::of(p).is_ok_and(|now| now != stamp) {
            last.edited.push(p.clone());
        }
    }
    Ok(Some(last))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    /// A journal cut off after its "about to" lines: one move to the Trash and one into place were made, one of
    /// each was not.
    #[test]
    fn a_cut_off_restore_is_worked_out_from_the_disk() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        let ino = |name: &str| fs::metadata(at(name)).unwrap().ino();
        for name in ["trashed", "placed", "staged", "current"] {
            fs::write(at(name), name).unwrap();
        }
        let state = at("state");
        let disk = here(&at("current"));
        let about_trash =
            |from: &str, to: &str, of: &str| move_to_trash(&at(from), &at(to), &at(of), disk);
        let about_place = |dest: &str, of: &str| put_at(&at(dest), ino(of), &at(of), disk);
        {
            let mut journal = Journal::new(&state, b"", false);
            journal
                .add(about_trash("old", "trashed", "trashed"))
                .unwrap();
            journal.add(about_place("placed", "placed")).unwrap();
            journal
                .add(about_trash("current", "in-trash", "current"))
                .unwrap();
            journal.add(about_place("current", "staged")).unwrap();
        }
        // A last line that was cut off.
        let mut file = OpenOptions::new()
            .append(true)
            .open(state.join(NAME))
            .unwrap();
        file.write_all(b"{\"Placed\":[[1").unwrap();

        let check = || {
            let last = read(&state).unwrap().unwrap();
            assert_eq!(last.trashed, [(at("old"), at("trashed"))]);
            assert_eq!(last.placed, [at("placed")]);
            assert_eq!(last.edited, Vec::<PathBuf>::new());
        };
        check();
        settle(&state).unwrap();
        check();
        // Settled: the answer no longer depends on the files keeping their inodes.
        fs::remove_file(at("placed")).unwrap();
        fs::remove_file(at("trashed")).unwrap();
        check();
    }

    fn here(path: &Path) -> u64 {
        file_system(path.parent().unwrap()).unwrap()
    }

    fn move_to_trash(from: &Path, to: &Path, like: &Path, disk: u64) -> Line {
        Line::AboutTrash {
            from: bytes(from),
            to: bytes(to),
            ino: fs::metadata(like).unwrap().ino(),
            stamp: Stamp::of(like).unwrap(),
            disk,
        }
    }

    fn put_at(dest: &Path, ino: u64, like: &Path, disk: u64) -> Line {
        Line::AboutPlace {
            dest: bytes(dest),
            ino,
            stamp: Stamp::of(like).unwrap(),
            disk,
        }
    }

    /// Every "about to" line gets its second one.
    #[test]
    fn what_was_not_done_is_said() {
        let dir = tempfile::tempdir().unwrap();
        let at = |name: &str| dir.path().join(name);
        fs::write(at("current"), "current").unwrap();
        fs::write(at("staged"), "staged").unwrap();
        let state = at("state");
        let disk = here(&at("current"));
        let mut journal = Journal::new(&state, b"", false);
        journal
            .add(move_to_trash(
                &at("current"),
                &at("in-trash"),
                &at("current"),
                disk,
            ))
            .unwrap();
        journal
            .add(put_at(&at("new"), 1, &at("staged"), disk))
            .unwrap();
        drop(journal);

        settle(&state).unwrap();
        let text = fs::read(state.join(NAME)).unwrap();
        let not_done: Vec<PathBuf> = lines(&text)
            .filter_map(|line| match line {
                Line::NotDone(p) => Some(path(&p)),
                _ => None,
            })
            .collect();
        assert_eq!(not_done, [at("in-trash"), at("new")]);
        // Said once.
        settle(&state).unwrap();
        assert_eq!(fs::read(state.join(NAME)).unwrap(), text);
    }

    #[test]
    fn a_second_restore_does_not_empty_a_running_ones_journal() {
        let dir = tempfile::tempdir().unwrap();
        let state = dir.path().join("state");
        let mut first = Journal::new(&state, b"", false);
        first.add(Line::Folder(b"/a".to_vec())).unwrap();
        let before = fs::read(state.join(NAME)).unwrap();
        let mut second = Journal::new(&state, b"", false);
        assert!(second.add(Line::Folder(b"/b".to_vec())).is_err());
        assert_eq!(fs::read(state.join(NAME)).unwrap(), before);
    }

    #[test]
    fn a_running_restore_is_not_settled() {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("a"), "a").unwrap();
        let state = dir.path().join("state");
        let mut journal = Journal::new(&state, b"", false);
        journal
            .add(put_at(
                &dir.path().join("a"),
                fs::metadata(dir.path().join("a")).unwrap().ino(),
                &dir.path().join("a"),
                here(&dir.path().join("a")),
            ))
            .unwrap();
        let before = fs::read(state.join(NAME)).unwrap();
        settle(&state).unwrap();
        assert_eq!(fs::read(state.join(NAME)).unwrap(), before);
    }
}
