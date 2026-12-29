//! What goes where, and what is in the way.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use backups_core::{
    ArchiveId, BackupPath, Cancel, Entry, Error, Index, Kind, LiveRoot, Result, Time,
};

use crate::fsat::{free_space, labeled, stat, writable};
use crate::{
    Blocked, Choice, Conflict, Item, Moved, Newer, PART, PART_FILES, Plan, Request, Target,
};

/// The listings a plan is made from: the [`Index`].
pub trait Listing {
    fn entry(&self, archive: ArchiveId, path: &BackupPath) -> Result<Entry>;
    fn list(&self, archive: ArchiveId, folder: &BackupPath) -> Result<Vec<Entry>>;
}

impl Listing for Index {
    fn entry(&self, archive: ArchiveId, path: &BackupPath) -> Result<Entry> {
        Index::entry(self, archive, path)
    }
    fn list(&self, archive: ArchiveId, folder: &BackupPath) -> Result<Vec<Entry>> {
        Index::list(self, archive, folder)
    }
}

/// Whether the path can only mean something below where it is put.
fn safe(path: &BackupPath) -> bool {
    !path.is_root() && path.parts().all(|p| p != b".." && !p.contains(&0))
}

fn kind_of(m: &Metadata) -> Kind {
    let t = m.file_type();
    if t.is_dir() {
        Kind::Folder
    } else if t.is_file() {
        Kind::File
    } else if t.is_symlink() {
        Kind::Symlink
    } else {
        Kind::Other
    }
}

/// `dir` as far as it exists, with links resolved, and the names still to be made below that. Links above what is
/// being restored are the user's own and are followed. `None` when a file or a broken link is on the way.
fn anchor(dir: &Path) -> Option<(PathBuf, PathBuf)> {
    let mut there = dir;
    let mut rest = Vec::new();
    loop {
        match stat(there) {
            Ok(Some(_)) => break,
            Ok(None) => {
                rest.push(there.file_name()?);
                there = there.parent()?;
            }
            Err(_) => return None,
        }
    }
    let base = fs::canonicalize(there).ok().filter(|p| p.is_dir())?;
    Some((base, rest.iter().rev().collect()))
}

fn conflict(entry: &Entry, path: &Path, m: &Metadata) -> Conflict {
    let kind = kind_of(m);
    let mtime = Time(
        m.mtime()
            .saturating_mul(1_000_000_000)
            .saturating_add(m.mtime_nsec()),
    );
    let same = kind == entry.kind
        && match kind {
            Kind::File => {
                m.len() == entry.size && entry.mtime.is_some_and(|t| t.micros() == mtime.micros())
            }
            Kind::Symlink => match (&entry.target, fs::read_link(path)) {
                (Some(a), Ok(b)) => a.0 == b.as_os_str().as_bytes(),
                _ => false,
            },
            // A named pipe holds nothing. Devices are not compared: the archive's numbers are not at hand.
            Kind::Other => {
                entry.mode & libc::S_IFMT == libc::S_IFIFO
                    && m.mode() & libc::S_IFMT == libc::S_IFIFO
            }
            _ => false,
        };
    let newer = match entry.mtime {
        Some(t) if t.micros() > mtime.micros() => Newer::Backup,
        Some(t) if t.micros() < mtime.micros() => Newer::Current,
        _ => Newer::Neither,
    };
    Conflict {
        kind,
        size: if kind == Kind::Folder { 0 } else { m.len() },
        mtime,
        newer,
        same,
    }
}

struct Planner<'a> {
    listing: &'a dyn Listing,
    request: &'a Request,
    cancel: &'a Cancel,
    /// Destinations already given to an item.
    taken: HashSet<PathBuf>,
    items: Vec<Item>,
    /// The permissions of folders of the archive already asked for.
    modes: HashMap<BackupPath, Option<u32>>,
}

impl Planner<'_> {
    fn free_name(&self, dir: &Path, name: &OsStr, folder: bool) -> OsString {
        (1..)
            .map(|n| labeled(name, &self.request.label, n, folder))
            .find(|new| {
                let path = dir.join(new);
                !self.taken.contains(&path) && matches!(stat(&path), Ok(None) | Err(_))
            })
            .expect("some number is free")
    }

    /// The permissions in the archive of the folders above `path`, the nearest first. A folder that is only the way
    /// to what was backed up has no time, and its permissions are not the user's.
    fn folder_modes(&mut self, path: &BackupPath) -> Vec<Option<u32>> {
        std::iter::successors(path.parent(), BackupPath::parent)
            .take_while(|p| !p.is_root())
            .map(|folder| {
                let listing = self.listing;
                let archive = self.request.archive;
                *self.modes.entry(folder.clone()).or_insert_with(|| {
                    let entry = listing.entry(archive, &folder).ok()?;
                    entry.mtime.map(|_| entry.mode & 0o7777)
                })
            })
            .collect()
    }

    fn item(&mut self, entry: &Entry, base: &Path, dest: PathBuf) -> Item {
        let folder = entry.kind == Kind::Folder;
        Item {
            path: entry.path.clone(),
            kind: entry.kind,
            size: entry.size,
            files: if folder { entry.files } else { 1 },
            mtime: entry.mtime,
            new_name: dest.clone(),
            dest,
            conflict: None,
            blocked: None,
            choice: Choice::KeepBoth,
            base: base.to_path_buf(),
            folder_modes: self.folder_modes(&entry.path),
        }
    }

    fn blocked(&mut self, entry: &Entry, dest: PathBuf, why: Blocked) {
        let mut item = self.item(entry, Path::new("/"), dest);
        item.blocked = Some(why);
        self.items.push(item);
    }

    /// Plans one entry to go to `dest`, whose folder is `base` or is to be made below it.
    fn place(&mut self, entry: &Entry, base: &Path, dest: PathBuf) -> Result<()> {
        if self.cancel.is_canceled() {
            return Err(Error::Canceled);
        }
        let moved = match &self.request.target {
            Target::Moved(moved) => Some(moved),
            _ => None,
        };
        if moved.is_some_and(|m| m.never.contains(&entry.path)) {
            return Ok(());
        }
        let (Some(parent), Some(name)) = (dest.parent(), dest.file_name()) else {
            self.blocked(entry, dest, Blocked::BadName);
            return Ok(());
        };
        let (parent, name) = (parent.to_path_buf(), name.to_owned());
        let folder = entry.kind == Kind::Folder;
        let there = match stat(&dest) {
            Ok(there) => there,
            Err(_) => {
                self.blocked(entry, dest, Blocked::NoPermission);
                return Ok(());
            }
        };
        let held = moved.is_some_and(|m| m.unless_there.contains(&entry.path));
        if held && there.is_some() {
            return Ok(());
        }
        // A folder that is not there yet is still taken apart when something in it is left out, or when it is too
        // large to come in one part.
        let apart = |m: &Moved| {
            let inside = |p: &BackupPath| *p != entry.path && p.is_in(&entry.path);
            entry.size > PART
                || entry.files > PART_FILES
                || m.never.iter().chain(&m.unless_there).any(inside)
        };
        if let (Some(moved), Some(now)) = (moved, &there) {
            // A folder here can hold what was made on this computer, and this app's own files: it is not taken away.
            if now.is_dir() && !folder {
                self.blocked(entry, dest, Blocked::FolderThere);
                return Ok(());
            }
            // A link to a folder may lead anywhere: it is neither followed nor replaced. And a folder that has to come
            // in pieces cannot take the place of a file in one step.
            if folder && (now.is_symlink() || !now.is_dir() && apart(moved)) {
                self.blocked(entry, dest, Blocked::NoFolder);
                return Ok(());
            }
        }
        let merge = folder
            && self.request.target != Target::NextTo
            && match &there {
                Some(m) => m.is_dir(),
                None => moved.is_some_and(apart),
            };
        if merge {
            for child in self.listing.list(self.request.archive, &entry.path)? {
                let child_dest = dest.join(OsStr::from_bytes(child.name()));
                if safe(&child.path) && child.path.parent().as_ref() == Some(&entry.path) {
                    self.place(&child, base, child_dest)?;
                } else {
                    self.blocked(&child, child_dest, Blocked::BadName);
                }
            }
            return Ok(());
        }

        let mut item = self.item(entry, base, dest.clone());
        // The nearest folder that is there is the one that has to be written to.
        let nearest = parent.ancestors().find(|p| p.is_dir()).unwrap_or(base);
        if !writable(nearest) {
            item.blocked = Some(Blocked::NoPermission);
        }
        match there {
            Some(m) => {
                let found = conflict(entry, &dest, &m);
                if found.same && self.request.target != Target::NextTo {
                    item.choice = Choice::Skip;
                }
                item.new_name = parent.join(self.free_name(&parent, &name, folder));
                item.conflict = Some(found);
                self.taken.insert(item.new_name.clone());
            }
            // Two chosen things of one name: the second gets another.
            None if self.taken.contains(&dest) => {
                item.dest = parent.join(self.free_name(&parent, &name, folder));
                item.new_name = item.dest.clone();
            }
            None => {}
        }
        self.taken.insert(item.dest.clone());
        self.items.push(item);
        Ok(())
    }
}

/// The chosen paths without those inside another one. The top of an archive stands for everything in it.
fn chosen(listing: &dyn Listing, request: &Request) -> Result<Vec<BackupPath>> {
    let mut paths = request.paths.clone();
    if paths.iter().any(BackupPath::is_root) {
        let all = listing.list(request.archive, &BackupPath::root())?;
        paths = all.into_iter().map(|e| e.path).collect();
    }
    paths.sort_by(|a, b| a.parts().cmp(b.parts()));
    paths.dedup_by(|next, kept| next.is_in(kept));
    Ok(paths)
}

/// `path` as seen from `folder`, which it is in.
pub(crate) fn under(path: &BackupPath, folder: &BackupPath) -> PathBuf {
    BackupPath::new(&path.as_bytes()[folder.as_bytes().len()..]).to_path()
}

/// Looks at the disk and the index; changes nothing.
pub fn plan(
    listing: &dyn Listing,
    root: &LiveRoot,
    request: &Request,
    cancel: &Cancel,
) -> Result<Plan> {
    let folder = match &request.target {
        Target::Folder(dir) => {
            let dir = fs::canonicalize(dir)?;
            if !dir.is_dir() {
                return Err(Error::Io(std::io::ErrorKind::NotADirectory.into()));
            }
            Some(dir)
        }
        _ => None,
    };
    let mut planner = Planner {
        listing,
        request,
        cancel,
        taken: HashSet::new(),
        items: Vec::new(),
        modes: HashMap::new(),
    };
    for path in chosen(listing, request)? {
        let entry = listing.entry(request.archive, &path)?;
        let wanted = match &folder {
            Some(dir) => dir.join(OsStr::from_bytes(path.name())),
            None => match &request.target {
                Target::Moved(m) if path.is_in(&m.from) => m.to.join(under(&path, &m.from)),
                _ => root.path_of(&path),
            },
        };
        if !safe(&path) {
            planner.blocked(&entry, wanted, Blocked::BadName);
            continue;
        }
        match wanted.parent().and_then(anchor) {
            Some((base, rest)) => {
                let dest = base.join(rest).join(wanted.file_name().unwrap_or_default());
                planner.place(&entry, &base, dest)?;
            }
            None => planner.blocked(&entry, wanted, Blocked::NoFolder),
        }
    }
    let free = planner
        .items
        .iter()
        .find(|i| i.blocked.is_none())
        .and_then(|i| free_space(&i.base).ok())
        .unwrap_or(u64::MAX);
    Ok(Plan {
        archive: request.archive,
        items: planner.items,
        free,
        label: request.label.clone(),
        in_parts: matches!(request.target, Target::Moved(_)),
        key: match &request.target {
            Target::Moved(m) => [
                &request.archive.0[..],
                m.from.as_bytes(),
                b"\0",
                m.to.as_os_str().as_bytes(),
            ]
            .concat(),
            _ => Vec::new(),
        },
        goes_on: false,
    })
}
