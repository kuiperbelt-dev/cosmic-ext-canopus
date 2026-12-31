//! Reading from any place in a file of a backup.

use std::collections::{HashMap, VecDeque};
use std::io::IoSlice;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use backups_core::{
    ArchiveId, BackupPath, Cancel, Contents, Error, Location, PieceId, Result, Session, SmallFile,
};

use backups_plan::sleep::Holds;

use crate::cache::{Cache, Data};
use crate::tell::{self, Said};
use crate::tree::Tree;
use crate::whole::Whole;

/// Contents kept in memory.
const CACHE: usize = 128 << 20;
/// Bytes fetched in one request. Several readers at once have room in the cache.
const AT_ONCE: u64 = 16 << 20;
/// Reads this far from where the last one ended still count as going through the file: the kernel reads ahead with
/// several requests, which may arrive in another order.
const NEAR: u64 = 4 << 20;
/// Files up to this size are read together with those that follow in the folder.
const SMALL: u64 = 64 << 10;
const SMALL_AT_ONCE: usize = 256;
/// Folders whose small files are remembered.
const FOLDERS: usize = 64;

/// The pieces of a file and where each ends.
struct Layout {
    ids: Vec<PieceId>,
    ends: Vec<u64>,
}

pub struct OpenFile {
    pub(crate) backup: ArchiveId,
    pub(crate) path: BackupPath,
    pub(crate) size: u64,
    layout: OnceLock<Layout>,
    /// Where the last read ended.
    next: AtomicU64,
    /// Somebody goes through the file from one end to the other.
    goes_on: AtomicBool,
    /// Pieces are being fetched ahead.
    filling: AtomicBool,
}

/// A part of the contents.
pub struct Part {
    /// Pieces, and what of each.
    slices: Vec<(Data, std::ops::Range<usize>)>,
}

impl Part {
    pub fn slices(&self) -> Vec<IoSlice<'_>> {
        let slices = self.slices.iter();
        slices.map(|(d, r)| IoSlice::new(&d[r.clone()])).collect()
    }
}

/// Extended attributes: names and values.
pub type Named = Arc<Vec<(Vec<u8>, Vec<u8>)>>;

struct Folder {
    backup: ArchiveId,
    path: BackupPath,
    files: Vec<SmallFile>,
    /// The file that was read last.
    last: Option<usize>,
}

pub struct Reading {
    session: Session,
    cache: Cache,
    folders: Mutex<VecDeque<Arc<Mutex<Folder>>>>,
    /// The repository was opened with the passphrase at least once.
    opened: AtomicBool,
    /// It was to be opened, so there may be something to let go of before the computer sleeps.
    asked: AtomicBool,
    /// Called when `asked` becomes true.
    pub on_asked: OnceLock<Box<dyn Fn() + Send + Sync>>,
    /// Told why a file could not be opened or read, each reason once in a while.
    pub on_failed: OnceLock<Box<dyn Fn(&'static str) + Send + Sync>>,
    location: Location,
    said: Said,
    /// Bytes of contents that came from the repository.
    read: AtomicU64,
    whole: Whole,
    named: Mutex<VecDeque<(ArchiveId, BackupPath, Named)>>,
    /// Whether the person agreed, in the window, to the plain command where borg's modules cannot be used.
    agreed: Box<dyn Fn() -> bool + Send + Sync>,
    waits: Mutex<Waits>,
    busy_for: Duration,
    /// Until then requests are told at once that a backup is running.
    busy_until: Mutex<Option<Instant>>,
}

/// The requests that may be waiting for the repository.
#[derive(Default)]
struct Waits {
    /// The computer is going to sleep. A program that waits in the kernel for an answer keeps it from doing so.
    asleep: bool,
    next: u64,
    cancels: HashMap<u64, Cancel>,
}

fn going_to_sleep() -> Error {
    Error::Io(std::io::Error::other("the computer is going to sleep"))
}

impl Part {
    fn of_whole(data: Data, from: u64, to: u64) -> Part {
        Part {
            slices: vec![(data, from as usize..to as usize)],
        }
    }
}

impl Layout {
    fn new(pieces: &[backups_core::Piece], size: u64) -> Result<Layout> {
        let mut end = 0;
        let ends: Vec<u64> = pieces
            .iter()
            .map(|p| {
                end += p.size;
                end
            })
            .collect();
        if end != size {
            return Err(Error::Damaged {
                detail: "the pieces do not add up".into(),
            });
        }
        Ok(Layout {
            ids: pieces.iter().map(|p| p.id).collect(),
            ends,
        })
    }

    /// The pieces that hold the bytes from `from` to `to`.
    fn pieces(&self, from: u64, to: u64) -> std::ops::Range<usize> {
        let first = self.ends.partition_point(|end| *end <= from);
        let last = self.ends.partition_point(|end| *end < to);
        first..(last + 1).min(self.ids.len())
    }

    fn cut(&self, data: Vec<Data>, first: usize, from: u64, to: u64) -> Result<Part> {
        let mut slices = Vec::with_capacity(data.len());
        for (n, data) in (first..).zip(data) {
            let start = if n == 0 { 0 } else { self.ends[n - 1] };
            if data.len() as u64 != self.ends[n] - start {
                return Err(Error::Damaged {
                    detail: "a piece has another size".into(),
                });
            }
            let a = from.max(start) - start;
            let b = to.min(self.ends[n]) - start;
            slices.push((data, a as usize..b as usize));
        }
        Ok(Part { slices })
    }
}

impl OpenFile {
    pub fn new(backup: ArchiveId, path: BackupPath, contents: Contents) -> Result<OpenFile> {
        if contents.damaged {
            return Err(Error::Damaged {
                detail: "parts of the file were lost".into(),
            });
        }
        let layout = OnceLock::new();
        if let Some(pieces) = &contents.pieces {
            let _ = layout.set(Layout::new(pieces, contents.size)?);
        }
        Ok(OpenFile {
            backup,
            path,
            size: contents.size,
            layout,
            next: AtomicU64::new(0),
            goes_on: AtomicBool::new(false),
            filling: AtomicBool::new(false),
        })
    }

    pub fn is_empty(&self) -> bool {
        self.size == 0
    }

    /// Notes a read, and says whether it goes on where the last one ended.
    fn moved(&self, from: u64, to: u64) -> bool {
        let last = self.next.swap(to, Ordering::Relaxed);
        let goes_on = from > 0 && from.abs_diff(last) <= NEAR;
        self.goes_on.store(goes_on, Ordering::Relaxed);
        goes_on
    }

    /// `None` when there is nothing from `offset` on.
    fn range(&self, offset: u64, size: u32) -> Option<(u64, u64)> {
        let to = offset.saturating_add(size.into()).min(self.size);
        (offset < to).then_some((offset, to))
    }
}

impl Reading {
    /// `largest` is the most bytes of whole files that are kept when the plain command has to be used.
    pub fn new(
        session: Session,
        location: Location,
        largest: u64,
        agreed: Box<dyn Fn() -> bool + Send + Sync>,
        busy_for: Duration,
    ) -> Reading {
        Reading {
            session,
            agreed,
            waits: Mutex::default(),
            busy_for,
            busy_until: Mutex::default(),
            on_failed: OnceLock::new(),
            location,
            said: Said::default(),
            read: AtomicU64::new(0),
            whole: Whole::new(largest),
            named: Mutex::default(),
            cache: Cache::new(CACHE),
            folders: Mutex::default(),
            opened: AtomicBool::new(false),
            asked: AtomicBool::new(false),
            on_asked: OnceLock::new(),
        }
    }

    /// Before every call that may open the repository for the first time.
    fn asking(&self) {
        if !self.asked.swap(true, Ordering::Relaxed)
            && let Some(told) = self.on_asked.get()
        {
            told();
        }
    }

    fn waits(&self) -> std::sync::MutexGuard<'_, Waits> {
        self.waits.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Does what a request of the kernel waits for, which `cancel` ends.
    fn waited_for<T>(&self, cancel: &Cancel, work: impl FnOnce() -> Result<T>) -> Result<T> {
        let busy_until = || self.busy_until.lock().unwrap_or_else(|e| e.into_inner());
        if busy_until().is_some_and(|until| Instant::now() < until) {
            return Err(Error::Busy);
        }
        let id = {
            let mut waits = self.waits();
            if waits.asleep {
                return Err(going_to_sleep());
            }
            waits.next += 1;
            let id = waits.next;
            waits.cancels.insert(id, cancel.clone());
            id
        };
        let done = work();
        let asleep = {
            let mut waits = self.waits();
            waits.cancels.remove(&id);
            waits.asleep
        };
        match done {
            Err(_) if asleep => Err(going_to_sleep()),
            Err(Error::Busy) => {
                *busy_until() = Some(Instant::now() + self.busy_for);
                Err(Error::Busy)
            }
            done => done,
        }
    }

    fn fetch(&self, backup: ArchiveId, ids: &[PieceId], cancel: &Cancel) -> Result<Vec<Vec<u8>>> {
        let all = self.session.fetch_pieces(backup, ids, cancel)?;
        let bytes = all.iter().map(|d| d.len() as u64).sum();
        self.read.fetch_add(bytes, Ordering::Relaxed);
        Ok(all)
    }

    /// How many bytes of contents came from the repository.
    pub fn bytes_read(&self) -> u64 {
        self.read.load(Ordering::Relaxed)
    }

    /// Says why, when the file that somebody wanted could not be had.
    pub fn failed(&self, error: &Error) {
        if let Some(told) = self.on_failed.get()
            && let Some(reason) = tell::reason(&self.location, error)
            && self.said.due(reason, Instant::now())
        {
            told(reason);
        }
    }

    /// The attributes of an entry. The last ones asked for are kept: a listing of names is followed by their values.
    pub fn attributes(
        &self,
        tree: &Tree,
        backup: ArchiveId,
        path: &BackupPath,
        cancel: &Cancel,
    ) -> Result<Named> {
        let kept = || self.named.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((.., named)) = kept().iter().find(|(b, p, _)| *b == backup && p == path) {
            return Ok(named.clone());
        }
        self.asking();
        let found = self.waited_for(cancel, || {
            self.with_reader(|| self.session.attributes(backup, path, cancel))
        })?;
        let named = Arc::new(tree.named(found));
        let mut kept = kept();
        kept.push_front((backup, path.clone(), named.clone()));
        kept.truncate(FOLDERS);
        Ok(named)
    }

    /// Refuses, at its opening, a file that is too large to be had whole: the kernel passes on the reason then, and
    /// none but "input/output error" later.
    pub fn admit(&self, file: &OpenFile) -> Result<()> {
        if self.session.uses_command() {
            self.whole.admit(file)?;
        }
        Ok(())
    }

    /// Does `work`. When borg's modules turn out to be unusable, the plain command takes over only with the person's
    /// agreement: it holds the repository for a whole file or list, and a backup that starts meanwhile fails.
    fn with_reader<T>(&self, work: impl Fn() -> Result<T>) -> Result<T> {
        match work() {
            Err(Error::ModulesUnusable { why, .. }) if (self.agreed)() => {
                self.session.use_command(&why)?;
                work()
            }
            done => done,
        }
    }

    /// Brings the index up to date. A failure is only logged: the backups shown stay.
    pub fn update(&self, cancel: &Cancel) {
        self.asking();
        let update = || self.session.update(None, cancel, &mut |_| {});
        match self.with_reader(update) {
            Ok(_) | Err(Error::Canceled) => {}
            Err(e) => cosmic_ext_log::warning!(
                "reading-failed",
                "New backups could not be read: {}",
                e.code()
            ),
        }
    }

    pub fn was_opened(&self) -> bool {
        self.opened.load(Ordering::Relaxed)
    }

    /// Opens the repository. Asked before the first file is opened: a program gets the reason for a failure then, but
    /// only "input/output error" when a read fails.
    pub fn open(&self, cancel: &Cancel) -> Result<()> {
        self.asking();
        self.waited_for(cancel, || self.with_reader(|| self.session.check(cancel)))?;
        self.opened.store(true, Ordering::Relaxed);
        Ok(())
    }

    /// The part when it is in memory, without waiting for anything.
    pub fn at_hand(&self, file: &OpenFile, offset: u64, size: u32) -> Option<Part> {
        let Some((from, to)) = file.range(offset, size) else {
            return Some(Part { slices: Vec::new() });
        };
        if self.session.uses_command() {
            let data = self.whole.at_hand(file)?;
            return Some(Part::of_whole(data, from, to));
        }
        let layout = file.layout.get()?;
        let pieces = layout.pieces(from, to);
        let data = self.cache.at_hand(&layout.ids[pieces.clone()])?;
        file.moved(from, to);
        layout.cut(data, pieces.start, from, to).ok()
    }

    /// Whether `fill` should be called, from another thread, because little is left ahead of who reads.
    pub fn should_fill(&self, file: &OpenFile) -> bool {
        if !file.goes_on.load(Ordering::Relaxed) || file.filling.load(Ordering::Relaxed) {
            return false;
        }
        let Some(layout) = file.layout.get() else {
            return false;
        };
        let next = file.next.load(Ordering::Relaxed);
        let near = layout.pieces(next, next + AT_ONCE / 2);
        self.cache.known(&layout.ids[near.clone()]) < near.len()
            && !file.filling.swap(true, Ordering::Relaxed)
    }

    /// Fetches what comes next in the file.
    pub fn fill(&self, file: &OpenFile) {
        if let Some(layout) = file.layout.get() {
            let next = file.next.load(Ordering::Relaxed);
            let ahead = layout.pieces(next, next + AT_ONCE);
            let ids = &layout.ids[ahead];
            let known = self.cache.known(ids);
            let average = file.size / layout.ids.len().max(1) as u64;
            let window = self.session.pieces_at_once(average);
            let ids = &ids[known..(known + window).min(ids.len())];
            // Whoever needs a piece that did not come gets the reason then.
            let cancel = Cancel::new();
            let _ = self.waited_for(&cancel, || {
                self.cache
                    .fill(ids, &|ids| self.fetch(file.backup, ids, &cancel))
            });
        }
        file.filling.store(false, Ordering::Relaxed);
    }

    /// The part, from the repository if need be.
    pub fn read(
        &self,
        tree: &Tree,
        file: &OpenFile,
        offset: u64,
        size: u32,
        cancel: &Cancel,
    ) -> Result<Part> {
        let Some((from, to)) = file.range(offset, size) else {
            return Ok(Part { slices: Vec::new() });
        };
        self.waited_for(cancel, || self.read_part(tree, file, from, to, cancel))
    }

    fn read_part(
        &self,
        tree: &Tree,
        file: &OpenFile,
        from: u64,
        to: u64,
        cancel: &Cancel,
    ) -> Result<Part> {
        if self.session.uses_command() {
            let data = self.whole.get(file, || self.whole_file(file, cancel))?;
            return Ok(Part::of_whole(data, from, to));
        }
        let layout = match file.layout.get() {
            Some(layout) => layout,
            None => {
                let pieces = self.session.pieces(file.backup, &file.path, cancel)?;
                let layout = Layout::new(&pieces, file.size)?;
                file.layout.get_or_init(|| layout)
            }
        };
        let goes_on = file.moved(from, to);
        let pieces = layout.pieces(from, to);
        let wanted = &layout.ids[pieces.clone()];
        let ahead = if goes_on {
            let average = file.size / layout.ids.len() as u64;
            let window = self.session.pieces_at_once(average);
            let start = pieces.end;
            let room = start + window.saturating_sub(wanted.len());
            let end = layout.pieces(from, from + AT_ONCE).end;
            layout.ids[start..room.min(end).max(start)].to_vec()
        } else if layout.ids.len() == 1 && file.size <= SMALL {
            self.neighbors(tree, file)
        } else {
            Vec::new()
        };
        let data = self.cache.get(wanted, &ahead, cancel, &|ids| {
            self.fetch(file.backup, ids, cancel)
        })?;
        layout.cut(data, pieces.start, from, to)
    }

    fn whole_file(&self, file: &OpenFile, cancel: &Cancel) -> Result<Vec<u8>> {
        let mut data = Vec::with_capacity(file.size as usize);
        self.session
            .read_file(file.backup, &file.path, None, &mut data, cancel)?;
        if data.len() as u64 != file.size {
            return Err(Error::Damaged {
                detail: "the file has another size".into(),
            });
        }
        self.read.fetch_add(file.size, Ordering::Relaxed);
        Ok(data)
    }

    /// The small files that follow in the folder, when this is not the first one read there: then somebody goes through
    /// all of them.
    fn neighbors(&self, tree: &Tree, file: &OpenFile) -> Vec<PieceId> {
        let Some(parent) = file.path.parent() else {
            return Vec::new();
        };
        let Some(folder) = self.folder(tree, file.backup, parent) else {
            return Vec::new();
        };
        let mut folder = folder.lock().unwrap_or_else(|e| e.into_inner());
        let name = file.path.name();
        let Some(here) = folder.files.iter().position(|f| f.name == name) else {
            return Vec::new();
        };
        let before = folder.last.replace(here);
        if before.is_none_or(|b| b >= here || here - b > 2 * SMALL_AT_ONCE) {
            return Vec::new();
        }
        let average = 4096;
        let most = self.session.pieces_at_once(average).min(SMALL_AT_ONCE);
        let next = folder.files[here + 1..].iter().take(most);
        next.map(|f| f.piece.id).collect()
    }

    fn folder(
        &self,
        tree: &Tree,
        backup: ArchiveId,
        path: BackupPath,
    ) -> Option<Arc<Mutex<Folder>>> {
        let mut folders = self.folders.lock().unwrap_or_else(|e| e.into_inner());
        let same = |f: &Arc<Mutex<Folder>>| {
            let f = f.lock().unwrap_or_else(|e| e.into_inner());
            f.backup == backup && f.path == path
        };
        if let Some(n) = folders.iter().position(same) {
            let folder = folders.remove(n)?;
            folders.push_front(folder.clone());
            return Some(folder);
        }
        let files = tree.ask(|i| i.small_files(backup, &path, SMALL)).ok()?;
        let folder = Arc::new(Mutex::new(Folder {
            backup,
            path,
            files,
            last: None,
        }));
        folders.push_front(folder.clone());
        folders.truncate(FOLDERS);
        Some(folder)
    }
}

impl Holds for Reading {
    fn is_open(&self) -> bool {
        self.asked.load(Ordering::Relaxed)
    }

    fn suspend(&self, within: Duration) {
        {
            let mut waits = self.waits();
            waits.asleep = true;
            waits.cancels.values().for_each(Cancel::cancel);
        }
        self.session.suspend(within);
    }

    fn resume(&self) {
        self.waits().asleep = false;
        self.session.resume();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use backups_core::Piece;

    fn layout() -> Layout {
        let piece = |n, size| Piece { id: [n; 32], size };
        Layout::new(&[piece(1, 10), piece(2, 5), piece(3, 7)], 22).unwrap()
    }

    #[test]
    fn cutting_keeps_to_the_range() {
        let data = vec![Arc::new(vec![b'b'; 5]), Arc::new(b"0123456".to_vec())];
        let part = layout().cut(data, 1, 14, 18).unwrap();
        let bytes: Vec<u8> = part.slices().iter().flat_map(|s| s.to_vec()).collect();
        assert_eq!(bytes, b"b012");
        assert!(layout().cut(vec![Arc::new(vec![0; 4])], 1, 10, 12).is_err());
    }

    #[test]
    fn sizes_must_add_up() {
        assert!(
            Layout::new(
                &[Piece {
                    id: [0; 32],
                    size: 3
                }],
                4
            )
            .is_err()
        );
    }
}
