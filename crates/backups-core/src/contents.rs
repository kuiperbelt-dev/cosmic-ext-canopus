//! Reading files out of the repository: one to a writer, or many into a staging folder.

use std::cell::RefCell;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{BufWriter, Write};
use std::ops::ControlFlow;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt};
use std::path::Path;

use crate::index::{At, Index, Place, Stored};
use crate::link::{ChunkId, Link, Wait};
use crate::pack::{self, Bad};
use crate::pieces;
use crate::store::is_folder;
use crate::{
    ArchiveId, BackupPath, Cancel, Error, ExtractProgress, Extracted, Kind, NotExtracted, Result,
};

/// Small files are read together, up to this many and this many bytes.
const FILES: usize = 256;
const BYTES: u64 = 4 << 20;
/// Bytes of file entries given to the reader at once.
const ENTRIES: usize = 1 << 20;

pub(crate) fn damaged() -> Error {
    Error::Damaged {
        detail: "a file is incomplete in the backup".into(),
    }
}

/// Whether there is something below `staging` at exactly this path, also on a disk that ignores case: there `sub/x` may
/// lead to `Sub/x`, which is another one.
pub(crate) fn is_there(staging: &Path, path: &BackupPath) -> bool {
    let mut folder = staging.to_path_buf();
    path.to_path().iter().all(|part| {
        let there = fs::read_dir(&folder)
            .is_ok_and(|mut names| names.any(|n| n.is_ok_and(|n| n.file_name() == part)));
        folder.push(part);
        there
    })
}

/// What `borg extract` lost below `staging` without a word, on a disk that ignores case: of two names that differ only in
/// that, it replaces the first by the second and puts the files of two folders into one. Both files of such a pair are
/// named, since nobody knows whose contents the one that is there has.
pub(crate) fn lost_without_a_word(
    index: &Index,
    archive: ArchiveId,
    paths: &[BackupPath],
    staging: &Path,
    cancel: &Cancel,
) -> Result<Vec<BackupPath>> {
    let mut there = HashSet::new();
    let mut todo = vec![BackupPath::root()];
    while let Some(folder) = todo.pop() {
        for entry in fs::read_dir(staging.join(folder.to_path()))? {
            let entry = entry?;
            let path = folder.join(entry.file_name().as_bytes());
            if entry.file_type()?.is_dir() {
                todo.push(path.clone());
            }
            there.insert(path);
        }
    }
    let (wanted, _) = collect(index, index.at(archive)?, paths, cancel)?;
    let key = |p: &BackupPath| String::from_utf8_lossy(p.as_bytes()).to_lowercase();
    // The command shows a question mark for a byte that is not UTF-8, so such a name says nothing.
    let gone: Vec<&BackupPath> = wanted
        .keys()
        .filter(|p| !there.contains(p) && !p.as_bytes().contains(&b'?'))
        .collect();
    let keys: HashSet<String> = gone.iter().map(|p| key(p)).collect();
    let pairs = wanted
        .values()
        .filter(|w| w.kind != Kind::Folder && there.contains(&w.path))
        .map(|w| &w.path)
        .filter(|p| !keys.is_empty() && keys.contains(&key(p)));
    Ok(gone.iter().copied().chain(pairs).cloned().collect())
}

/// Writes a file, or its first `limit` bytes.
pub(crate) fn read_file(
    link: &Link,
    archive: ArchiveId,
    file: &Stored,
    limit: u64,
    out: &mut dyn Write,
    wait: &Wait,
) -> Result<u64> {
    if file.partial {
        // The index knows the file only from the `borg` command.
        let (data, size) = from_list(link, archive, &file.entry.path, wait)?;
        return read(link, &data, size, file.damaged, limit, out, wait);
    }
    let data = file.data.as_deref().unwrap_or_default();
    read(link, data, file.entry.size, file.damaged, limit, out, wait)
}

pub(crate) type Each<'a> = &'a mut dyn FnMut(&[u8]) -> Result<ControlFlow<(), usize>>;

/// Goes through the file list of an archive until `each` says that it has what it wants. `each` gets a run of entries,
/// of which the last may be cut off, and returns how much of it is done with.
pub(crate) fn walk_list(link: &Link, archive: ArchiveId, wait: &Wait, each: Each) -> Result<()> {
    let items = link.archive(archive, wait)?.items;
    let mut data: Vec<u8> = Vec::new();
    let mut left = &items[..];
    let mut size = 1 << 16;
    while !left.is_empty() {
        let (ids, then) = left.split_at(link.window(size).min(left.len()));
        left = then;
        let pieces = link.fetch(ids, wait)?;
        size = pieces.iter().map(|p| p.len() as u64).sum::<u64>() / ids.len() as u64;
        for piece in pieces {
            data.extend(piece);
        }
        match each(&data)? {
            ControlFlow::Break(()) => return Ok(()),
            ControlFlow::Continue(used) => drop(data.drain(..used)),
        }
        link.step_aside();
    }
    Ok(())
}

/// The ids of a file's contents and its size, from the file list of the archive.
fn from_list(
    link: &Link,
    archive: ArchiveId,
    path: &BackupPath,
    wait: &Wait,
) -> Result<(Vec<u8>, u64)> {
    let pieces = pieces::by_list(link, archive, path, None, wait)?;
    let ids: Vec<ChunkId> = pieces.iter().map(|p| p.id).collect();
    Ok((ids.concat(), pieces.iter().map(|p| p.size).sum()))
}

/// Writes the first `limit` bytes of the pieces `data`.
fn read(
    link: &Link,
    data: &[u8],
    whole: u64,
    broken: bool,
    limit: u64,
    out: &mut dyn Write,
    wait: &Wait,
) -> Result<u64> {
    let ids = data.as_chunks::<32>().0;
    let want = whole.min(limit);
    let mut done = 0;
    // The first piece alone, because it is all of most files and enough for most previews.
    let mut window = 1;
    let size = whole / ids.len().max(1) as u64;
    let mut left = ids;
    while done < want {
        if wait.cancel.is_canceled() {
            return Err(Error::Canceled);
        }
        if left.is_empty() {
            return Err(damaged());
        }
        let (now, then) = left.split_at(window.min(left.len()));
        for piece in link.fetch(now, wait)? {
            let n = (want - done).min(piece.len() as u64);
            out.write_all(&piece[..n as usize])?;
            done += n;
        }
        left = then;
        window = link.window(size);
        link.step_aside();
    }
    if broken {
        return Err(damaged());
    }
    Ok(done)
}

/// One thing to extract.
struct Wanted {
    path: BackupPath,
    kind: Kind,
    size: u64,
    data: Option<Vec<u8>>,
    version: i64,
    piece: Option<i64>,
    /// The newest archive has it too.
    open: bool,
    link: Option<i64>,
    /// Reading it needs the archive's own list: the index does not know its contents.
    partial: bool,
    damaged: bool,
}

impl Wanted {
    fn new(v: Stored) -> Wanted {
        Wanted {
            version: v.id,
            open: v.is_open(),
            path: v.entry.path,
            kind: v.entry.kind,
            size: v.entry.size,
            data: v.data,
            piece: v.piece,
            link: v.link,
            partial: v.partial,
            damaged: v.damaged,
        }
    }
}

/// Everything at and below `paths` at an archive, each once, and the paths that are not there.
fn collect(
    index: &Index,
    at: At,
    paths: &[BackupPath],
    cancel: &Cancel,
) -> Result<(BTreeMap<BackupPath, Wanted>, Vec<BackupPath>)> {
    let _steady = index.steady()?;
    let mut out = BTreeMap::new();
    let mut missing = Vec::new();
    for path in paths {
        let before = out.len();
        let mut todo: Vec<(i64, BackupPath)> = Vec::new();
        if path.is_root() {
            todo.push((crate::store::ROOT, path.clone()));
        } else {
            match index.stored_at(at, path) {
                Ok((id, v)) => {
                    if v.entry.kind == Kind::Folder {
                        todo.push((id, path.clone()));
                    }
                    out.insert(path.clone(), Wanted::new(v));
                }
                Err(Error::NoSuchPath) => {
                    todo.extend(index.way_id(at, path)?.map(|id| (id, path.clone())))
                }
                Err(e) => return Err(e),
            }
        }
        let asked = out.contains_key(path);
        while let Some((id, folder)) = todo.pop() {
            if cancel.is_canceled() {
                return Err(Error::Canceled);
            }
            let (there, bare) = index.children(at, id, &folder)?;
            for (id, v) in there {
                if v.entry.kind == Kind::Folder {
                    todo.push((id, v.entry.path.clone()));
                }
                out.insert(v.entry.path.clone(), Wanted::new(v));
            }
            todo.extend(bare.into_iter().map(|(id, name)| (id, folder.join(name))));
        }
        if !asked && out.len() == before {
            missing.push(path.clone());
        }
    }
    Ok((out, missing))
}

pub(crate) fn extract<'a>(
    link: &'a Link,
    index: &Index,
    archive: ArchiveId,
    paths: &[BackupPath],
    staging: &'a Path,
    wait: &'a Wait<'a>,
    progress: &'a RefCell<&'a mut dyn FnMut(ExtractProgress)>,
) -> Result<Extracted> {
    let at = index.at(archive)?;
    let (mut wanted, missing) = collect(index, at, paths, wait.cancel)?;
    let total = wanted.values().filter(|w| w.kind != Kind::Folder).count() as u64;
    let total_bytes = wanted
        .values()
        .filter(|w| w.kind == Kind::File)
        .map(|w| w.size)
        .sum();
    let mut job = Job {
        link,
        staging,
        wait,
        progress,
        total,
        total_bytes,
        out: Extracted {
            missing,
            ..Extracted::default()
        },
        last: Vec::new(),
        folders: Vec::new(),
        names: HashMap::new(),
        made: RefCell::default(),
    };
    job.report();

    // Entries are taken from the pieces of the file list that the index points to, all of one piece together.
    let mut by_piece: HashMap<Place, (i64, Vec<BackupPath>)> = HashMap::new();
    let mut lost: HashSet<BackupPath> = HashSet::new();
    let open = wanted.values().filter(|w| w.open).map(|w| w.version);
    let mut newest = index.newest_places(at.series, &open.collect())?;
    let mut noted: HashMap<i64, Place> = HashMap::new();
    for w in wanted.values() {
        let place = match (newest.remove(&w.version), w.piece) {
            _ if w.partial => None,
            (Some(place), _) => Some(place),
            (None, Some(piece)) => {
                if let Entry::Vacant(new) = noted.entry(piece) {
                    new.insert(index.piece(piece)?);
                }
                Some(noted[&piece].clone())
            }
            (None, None) => None,
        };
        match place {
            Some(p) => {
                let (first, paths) = by_piece.entry(p).or_insert((w.version, Vec::new()));
                *first = w.version.min(*first);
                paths.push(w.path.clone());
            }
            None => drop(lost.insert(w.path.clone())),
        }
    }
    // About in the order of the file list, which is that of the contents in the repository.
    let mut by_piece: Vec<_> = by_piece.into_iter().collect();
    by_piece.sort_by_key(|(_, (first, _))| *first);
    for ((chunks, start), (_, paths)) in by_piece {
        let data = match link.fetch(&chunks, wait) {
            Ok(data) => data,
            // The piece went with an archive that was removed. This archive has the entries elsewhere.
            Err(Error::Damaged { .. }) => {
                lost.extend(paths);
                continue;
            }
            Err(e) => return Err(e),
        };
        let start = if data.len() > 1 {
            data[0].len().saturating_sub(start)
        } else {
            start
        };
        let mut open: HashSet<BackupPath> = paths.into_iter().collect();
        job.entries(
            archive,
            data.concat().get(start..).unwrap_or_default(),
            &mut wanted,
            &mut open,
        )?;
        lost.extend(open);
    }
    if !lost.is_empty() {
        job.scan(archive, &mut wanted, &mut lost)?;
        for path in lost {
            job.failed(&path, "not found in the backup", false);
        }
    }
    job.finish()?;
    Ok(job.out)
}

struct Job<'a> {
    link: &'a Link,
    staging: &'a Path,
    wait: &'a Wait<'a>,
    progress: &'a RefCell<&'a mut dyn FnMut(ExtractProgress)>,
    total: u64,
    total_bytes: u64,
    out: Extracted,
    /// Links, pipes and devices, with their entries: made after all files, so that no file is written through a link.
    last: Vec<(BackupPath, Vec<u8>)>,
    /// Folders with their entries: finished at the end, because files that come change a folder's time.
    folders: Vec<(BackupPath, Vec<u8>)>,
    /// Of each file with several names, the one that is written.
    names: HashMap<i64, BackupPath>,
    /// The folders that were made.
    made: RefCell<HashSet<BackupPath>>,
}

/// A file that is about to be written, with its entry.
struct Ready<'w> {
    wanted: &'w Wanted,
    entry: &'w [u8],
}

impl Job<'_> {
    fn report(&self) {
        (self.progress.borrow_mut())(ExtractProgress::Files {
            done: self.out.files,
            total: self.total,
            bytes: self.out.bytes,
            total_bytes: self.total_bytes,
        });
    }

    /// Extracts those of the entries in `data` that are in `open`, and takes them out of it. `data` may end inside an
    /// entry; the length up to there is returned.
    fn entries(
        &mut self,
        archive: ArchiveId,
        data: &[u8],
        wanted: &mut BTreeMap<BackupPath, Wanted>,
        open: &mut HashSet<BackupPath>,
    ) -> Result<usize> {
        let mut at = 0;
        let mut files: Vec<(Wanted, &[u8])> = Vec::new();
        while at < data.len() && !open.is_empty() {
            let item = match pack::item(&data[at..]) {
                Ok(item) => item,
                Err(Bad::Short) => break,
                Err(Bad::Wrong) => return Err(damaged()),
            };
            at += item.raw.len();
            let path = BackupPath::new(item.path);
            if item.part || !open.contains(&path) {
                continue;
            }
            let Some(mut w) = wanted.remove(&path) else {
                continue;
            };
            open.remove(&path);
            if is_folder(item.mode) {
                match self.folder(&path) {
                    Ok(()) => self.folders.push((path, item.raw.to_vec())),
                    Err(e) => self.skip(&path, e)?,
                }
            } else if item.mode & libc::S_IFMT == libc::S_IFREG {
                if let Some(chunks) = item.chunks.clone().filter(|_| w.partial) {
                    w.data = Some(chunks);
                    w.size = item.size.unwrap_or(item.chunk_bytes);
                }
                if let Some(link) = w.link {
                    if self.names.contains_key(&link) {
                        // It gets its permissions through the name that is there already, which must be written by now.
                        self.write(&std::mem::take(&mut files))?;
                    }
                    if let Some(there) = self.names.get(&link).cloned() {
                        self.another_name(&there, &path)?;
                        continue;
                    }
                }
                if w.partial && w.data.is_none() && item.source.is_some() {
                    // The name that has the contents was not asked for.
                    match from_list(self.link, archive, &path, self.wait) {
                        Ok((data, size)) => (w.data, w.size) = (Some(data), size),
                        Err(e) => {
                            self.skip(&path, e)?;
                            continue;
                        }
                    }
                }
                if let Some(link) = w.link {
                    self.names.insert(link, path);
                }
                files.push((w, item.raw));
                if files.len() >= FILES || files.iter().map(|f| f.0.size).sum::<u64>() >= BYTES {
                    self.write(&std::mem::take(&mut files))?;
                }
            } else {
                self.last.push((path, item.raw.to_vec()));
            }
        }
        self.write(&files)?;
        Ok(at)
    }

    /// Goes through the archive's whole file list for what is still missing.
    fn scan(
        &mut self,
        archive: ArchiveId,
        wanted: &mut BTreeMap<BackupPath, Wanted>,
        open: &mut HashSet<BackupPath>,
    ) -> Result<()> {
        let (link, wait) = (self.link, self.wait);
        walk_list(link, archive, wait, &mut |data| {
            let used = self.entries(archive, data, wanted, open)?;
            Ok(if open.is_empty() {
                ControlFlow::Break(())
            } else {
                ControlFlow::Continue(used)
            })
        })
    }

    /// Makes a folder and those above it. A name that is taken by anything but a folder made for this very path is an
    /// error: on a disk that ignores case, two folders would become one.
    fn folder(&self, path: &BackupPath) -> Result<()> {
        if path.is_root() || self.made.borrow().contains(path) {
            return Ok(());
        }
        if let Some(parent) = path.parent() {
            self.folder(&parent)?;
        }
        // Private until the entry's own permissions are set.
        fs::DirBuilder::new()
            .mode(0o700)
            .create(self.staging.join(path.to_path()))?;
        self.made.borrow_mut().insert(path.clone());
        Ok(())
    }

    fn failed(&mut self, path: &BackupPath, why: impl ToString, left: bool) {
        self.out.failed.push(NotExtracted {
            path: path.clone(),
            why: why.to_string(),
            left,
        });
    }

    /// Goes on without this one, unless the cause stops everything.
    fn skip(&mut self, path: &BackupPath, e: Error) -> Result<()> {
        match e {
            Error::Damaged { .. } | Error::Io(_) if !full(&e) => {
                self.failed(path, e, is_there(self.staging, path));
                Ok(())
            }
            e => Err(e),
        }
    }

    fn done(&mut self, bytes: u64) {
        self.out.files += 1;
        self.out.bytes += bytes;
    }

    fn another_name(&mut self, there: &BackupPath, path: &BackupPath) -> Result<()> {
        let at = |p: &BackupPath| self.staging.join(p.to_path());
        let made = self
            .above(path)
            .and_then(|()| Ok(fs::hard_link(at(there), at(path))?));
        match made {
            Ok(()) => self.done(0),
            Err(e) => self.skip(path, e)?,
        }
        Ok(())
    }

    /// Makes the folder that `path` is in.
    fn above(&self, path: &BackupPath) -> Result<()> {
        path.parent().map_or(Ok(()), |parent| self.folder(&parent))
    }

    /// Writes files: the small ones together, a large one by itself in several steps.
    fn write(&mut self, files: &[(Wanted, &[u8])]) -> Result<()> {
        let files: Vec<Ready> = files
            .iter()
            .map(|(wanted, entry)| Ready { wanted, entry })
            .collect();
        // The entries of the files that were written, one after the other, and their paths.
        let mut entries: Vec<u8> = Vec::new();
        let mut there: Vec<&Wanted> = Vec::new();
        let ids = |w: &Wanted| {
            w.data
                .as_deref()
                .unwrap_or_default()
                .as_chunks::<32>()
                .0
                .to_vec()
        };
        let (small, large): (Vec<Ready>, Vec<Ready>) =
            files.into_iter().partition(|f| ids(f.wanted).len() <= 1);
        let mut together: Vec<ChunkId> = small.iter().flat_map(|f| ids(f.wanted)).collect();
        let mut seen = HashSet::new();
        together.retain(|i| seen.insert(*i));
        let mut pieces: HashMap<ChunkId, Vec<u8>> = HashMap::new();
        let bytes: u64 = small.iter().map(|f| f.wanted.size).sum();
        let size = bytes / together.len().max(1) as u64;
        let mut left = &together[..];
        while !left.is_empty() {
            let (ids, then) = left.split_at(self.link.window(size).min(left.len()));
            left = then;
            match self.link.fetch(ids, self.wait) {
                Ok(data) => pieces.extend(ids.iter().copied().zip(data)),
                // One of them is lost; then each is asked for by itself, so that the others are saved.
                Err(Error::Damaged { .. }) => {
                    for id in ids {
                        match self.link.fetch(&[*id], self.wait) {
                            Ok(mut data) => drop(pieces.insert(*id, data.remove(0))),
                            Err(Error::Damaged { .. }) => {}
                            Err(e) => return Err(e),
                        }
                    }
                }
                Err(e) => return Err(e),
            }
        }
        for f in small.iter().chain(&large) {
            let ids = ids(f.wanted);
            let written = match ids.as_slice() {
                [] => self.write_one(f.wanted, &mut std::iter::empty()),
                [id] => self.write_one(
                    f.wanted,
                    &mut std::iter::once(
                        pieces.get(id).map(|p| vec![p.clone()]).ok_or_else(damaged),
                    ),
                ),
                many => {
                    let size = f.wanted.size / many.len() as u64;
                    let mut left = many;
                    let mut next = || {
                        let (ids, then) = left.split_at(self.link.window(size).min(left.len()));
                        left = then;
                        (!ids.is_empty()).then(|| self.link.fetch(ids, self.wait))
                    };
                    self.write_one(f.wanted, &mut std::iter::from_fn(&mut next))
                }
            };
            match written {
                Ok(()) => {
                    entries.extend(f.entry);
                    there.push(f.wanted);
                    self.done(f.wanted.size);
                    if ids.len() > 1 {
                        self.report();
                    }
                }
                Err(e) => {
                    self.skip(&f.wanted.path, e)?;
                    self.not_first(f.wanted);
                }
            }
        }
        if !there.is_empty() {
            for (n, why, left) in self
                .link
                .attributes(self.staging, &entries, self.wait.cancel)?
            {
                if let Some(w) = there.get(n) {
                    self.failed(&w.path, why, left);
                    self.not_first(w);
                }
            }
        }
        self.report();
        Ok(())
    }

    /// The next name of a file that failed is written like a first one.
    fn not_first(&mut self, w: &Wanted) {
        if let Some(link) = w.link {
            self.names.remove(&link);
        }
    }

    /// Writes one file. When that fails, nothing of it is left.
    fn write_one(
        &self,
        w: &Wanted,
        pieces: &mut dyn Iterator<Item = Result<Vec<Vec<u8>>>>,
    ) -> Result<()> {
        self.above(&w.path)?;
        let at = self.staging.join(w.path.to_path());
        let file: File = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW)
            .open(&at)?;
        let made = file.metadata()?;
        let written = self.fill(w, file, pieces);
        if written.is_err() {
            let same = |now: &fs::Metadata| (now.dev(), now.ino()) == (made.dev(), made.ino());
            if fs::symlink_metadata(&at).is_ok_and(|now| same(&now)) {
                let _ = fs::remove_file(&at); // Whether it worked is looked up by `skip`.
            }
        }
        written
    }

    fn fill(
        &self,
        w: &Wanted,
        file: File,
        pieces: &mut dyn Iterator<Item = Result<Vec<Vec<u8>>>>,
    ) -> Result<()> {
        let mut out = BufWriter::new(file);
        let mut size = 0;
        for some in pieces {
            for piece in some? {
                out.write_all(&piece)?;
                size += piece.len() as u64;
            }
            self.link.step_aside();
            if self.wait.cancel.is_canceled() {
                return Err(Error::Canceled);
            }
        }
        out.flush()?;
        if size != w.size || w.damaged {
            return Err(damaged());
        }
        Ok(())
    }

    /// Links and the like, then folders from the deepest up.
    fn finish(&mut self) -> Result<()> {
        let mut last = Vec::new();
        for (path, entry) in std::mem::take(&mut self.last) {
            match self.above(&path) {
                Ok(()) => last.push((path, entry)),
                Err(e) => self.skip(&path, e)?,
            }
        }
        let failed_before = self.out.failed.len();
        self.finish_some(&last)?;
        self.out.files += (last.len() - (self.out.failed.len() - failed_before)) as u64;
        let mut folders = std::mem::take(&mut self.folders);
        folders.sort_by(|a, b| b.0.cmp(&a.0));
        self.finish_some(&folders)?;
        self.report();
        Ok(())
    }

    fn finish_some(&mut self, all: &[(BackupPath, Vec<u8>)]) -> Result<()> {
        let mut from = 0;
        while from < all.len() {
            if self.wait.cancel.is_canceled() {
                return Err(Error::Canceled);
            }
            let mut entries = Vec::new();
            let mut to = from;
            while to < all.len() && entries.len() < ENTRIES {
                entries.extend(&all[to].1);
                to += 1;
            }
            for (n, why, left) in self
                .link
                .attributes(self.staging, &entries, self.wait.cancel)?
            {
                if let Some((path, _)) = all[from..to].get(n) {
                    self.failed(path, why, left);
                }
            }
            from = to;
        }
        Ok(())
    }
}

/// A full disk ends the whole extract, not one file.
fn full(e: &Error) -> bool {
    matches!(e, Error::Io(e) if matches!(e.kind(), std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded))
}
