//! What is different between two backups, or between a backup and the disk.
//!
//! Only the versions that end or begin between the two are read, so what is the same in both costs nothing.

use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap};

use rusqlite::params;

use crate::changes::{Side, side};
use crate::index::At;
use crate::live::NEARLY;
use crate::store::{PARTIAL, ROOT};
use crate::{ArchiveId, BackupPath, Cancel, Error, Index, Kind, LiveRoot, Result};

/// How many files of each kind a comparison names. The totals count them all.
pub const MOST_FILES: usize = 1000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum What {
    Added,
    Changed,
    Deleted,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileChange {
    pub path: BackupPath,
    pub what: What,
    /// The size in the newer one; of a deleted file, the size it had.
    pub size: u64,
    /// How much larger the file is than before: all of it when added, minus all of it when deleted.
    pub grown: i64,
}

/// What differs below a folder. Only files and links count, not folders.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Changed {
    pub added: u64,
    pub changed: u64,
    pub deleted: u64,
    /// How much larger all files are together.
    pub grown: i64,
    /// Files with the same contents and other permissions or dates. Not among `files`.
    pub attributes_only: u64,
    /// The largest of each kind, at most `MOST_FILES` of it, all together largest first.
    pub files: Vec<FileChange>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Between {
    Changed(Changed),
    /// One of the two is still to be read, or could not be.
    NotRead,
    /// The two are backups of different things.
    OtherSeries,
}

/// Size, then the order it came in, how much it grew, and what names it.
type Kept<T> = Reverse<(u64, Reverse<u64>, i64, T)>;

/// Both sides of a path that differs; the second field of a side says that its contents are not known.
type Sides = [Option<(Side, bool)>; 2];

/// Counts changes and keeps the largest of each kind. `T` names a file until its path is needed.
pub(crate) struct Sum<T> {
    pub totals: Changed,
    most: [BinaryHeap<Kept<T>>; 3],
    seen: u64,
}

impl<T: Ord> Sum<T> {
    pub fn new() -> Sum<T> {
        Sum {
            totals: Changed::default(),
            most: Default::default(),
            seen: 0,
        }
    }

    pub fn add(&mut self, what: What, size: u64, grown: i64, of: T) {
        let t = &mut self.totals;
        *match what {
            What::Added => &mut t.added,
            What::Changed => &mut t.changed,
            What::Deleted => &mut t.deleted,
        } += 1;
        t.grown += grown;
        let most = &mut self.most[what as usize];
        self.seen += 1;
        most.push(Reverse((size, Reverse(self.seen), grown, of)));
        if most.len() > MOST_FILES {
            most.pop();
        }
    }

    pub fn finish(self, mut path: impl FnMut(T) -> Result<BackupPath>) -> Result<Changed> {
        let mut out = self.totals;
        for (most, what) in self
            .most
            .into_iter()
            .zip([What::Added, What::Changed, What::Deleted])
        {
            for Reverse((size, _, grown, of)) in most {
                out.files.push(FileChange {
                    path: path(of)?,
                    what,
                    size,
                    grown,
                });
            }
        }
        out.files.sort_by(|a, b| {
            b.size
                .cmp(&a.size)
                .then_with(|| a.path.as_bytes().cmp(b.path.as_bytes()))
        });
        Ok(out)
    }
}

/// A comparison of a folder of a backup with the disk. What is in the backup is compared when this is made; the caller,
/// who knows what a backup takes, then tells the files there are with `found`, and those the backup lacks count as added.
pub struct Since<'i> {
    index: &'i Index,
    at: At,
    sum: Sum<BackupPath>,
    /// The ids of the folders that were asked for.
    folders: HashMap<BackupPath, Option<i64>>,
}

impl Since<'_> {
    pub fn found(&mut self, path: BackupPath, size: u64) -> Result<()> {
        let there = match self.id(&path)? {
            Some(id) => self.index.version_at(self.at, id, &path)?,
            None => None,
        };
        if there.is_none_or(|v| v.entry.kind == Kind::Folder) {
            self.sum.add(What::Added, size, size as i64, path);
        }
        Ok(())
    }

    fn id(&mut self, path: &BackupPath) -> Result<Option<i64>> {
        let Some(parent) = path.parent() else {
            return Ok(Some(ROOT));
        };
        let folder = match self.folders.get(&parent) {
            Some(id) => *id,
            None => {
                let id = self.id(&parent)?;
                self.folders.insert(parent, id);
                id
            }
        };
        let Some(folder) = folder else {
            return Ok(None);
        };
        self.index.child(folder, path.name())
    }

    pub fn finish(self) -> Result<Changed> {
        self.sum.finish(Ok)
    }
}

/// Whether two sides of a file have the same contents, as far as is known.
fn same_contents(old: &(Side, bool), new: &(Side, bool)) -> bool {
    let ((old, a), (new, b)) = (old, new);
    old.size == new.size && old.data == new.data && (!(*a || *b) || old.mtime == new.mtime)
}

impl Index {
    /// What differs below `folder` between two archives, in whichever order they are given.
    pub fn between(
        &self,
        one: ArchiveId,
        other: ArchiveId,
        folder: &BackupPath,
    ) -> Result<Between> {
        let _same = self.steady()?;
        let (Ok(one_at), Ok(other_at)) = (self.at(one), self.at(other)) else {
            // Says so when one of them is not known at all.
            self.archive(one)?;
            self.archive(other)?;
            return Ok(Between::NotRead);
        };
        if one_at.series != other_at.series {
            return Ok(Between::OtherSeries);
        }
        let (old, new) = if one_at.n <= other_at.n {
            (one_at, other_at)
        } else {
            (other_at, one_at)
        };
        let Some(folder) = self.path_id(folder)? else {
            return Ok(Between::Changed(Changed::default()));
        };
        let mut sides = self.sides(old, new)?;
        let mut sum: Sum<i64> = Sum::new();
        let mut inside: HashMap<i64, bool> = HashMap::from([(folder, true)]);
        let mut known = HashMap::new();
        let mut paths: Vec<i64> = sides.keys().copied().collect();
        paths.sort_unstable();
        for path in paths {
            let [was, is] = sides.remove(&path).unwrap_or_default();
            let was = was.filter(|s| !s.0.folder);
            let is = is.filter(|s| !s.0.folder);
            if was.is_none() && is.is_none() {
                continue;
            }
            if folder != ROOT && !self.is_below(path, &mut inside)? {
                continue;
            }
            match (was, is) {
                (None, Some((is, _))) => sum.add(What::Added, is.size as u64, is.size, path),
                (Some((was, _)), None) => sum.add(What::Deleted, was.size as u64, -was.size, path),
                (Some(a), Some(b)) if !same_contents(&a, &b) => {
                    let (a, b) = (a.0, b.0);
                    sum.add(What::Changed, b.size as u64, b.size - a.size, path);
                }
                (Some(a), Some(b)) => {
                    sum.totals.attributes_only += u64::from(a.0 != b.0);
                }
                (None, None) => {}
            }
        }
        sum.finish(|id| self.path_of(id, &mut known))
            .map(Between::Changed)
    }

    /// Starts comparing what is below `folder` in an archive with the disk, by size and time alone. `None` when the
    /// archive is still to be read.
    pub fn since(
        &self,
        archive: ArchiveId,
        folder: &BackupPath,
        live: &LiveRoot,
        cancel: &Cancel,
    ) -> Result<Option<Since<'_>>> {
        let Ok(at) = self.at(archive) else {
            self.archive(archive)?;
            return Ok(None);
        };
        let mut since = Since {
            index: self,
            at,
            sum: Sum::new(),
            folders: HashMap::new(),
        };
        let mut todo: Vec<(i64, BackupPath)> = self
            .path_id(folder)?
            .map(|id| (id, folder.clone()))
            .into_iter()
            .collect();
        while let Some((id, path)) = todo.pop() {
            if cancel.is_canceled() {
                return Err(Error::Canceled);
            }
            let (there, bare) = self.children(at, id, &path)?;
            todo.extend(bare.into_iter().map(|(id, name)| (id, path.join(name))));
            for (id, v) in there {
                let entry = v.entry;
                if entry.kind == Kind::Folder {
                    todo.push((id, entry.path));
                    continue;
                }
                let size = entry.size;
                let meta = match std::fs::symlink_metadata(live.path_of(&entry.path)) {
                    Ok(meta) if !meta.is_dir() => meta,
                    Err(e)
                        if !matches!(
                            e.kind(),
                            std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                        ) =>
                    {
                        continue;
                    }
                    _ => {
                        since
                            .sum
                            .add(What::Deleted, size, -(size as i64), entry.path);
                        continue;
                    }
                };
                let changed = if entry.kind == Kind::Symlink {
                    let target = std::fs::read_link(live.path_of(&entry.path)).ok();
                    target.map(|t| t.into_os_string().into_encoded_bytes())
                        != entry.target.as_ref().map(|t| t.0.clone())
                } else {
                    use std::os::unix::fs::MetadataExt;
                    let mtime = meta.mtime().saturating_mul(1_000_000_000) + meta.mtime_nsec();
                    meta.len() != size
                        || mtime.abs_diff(entry.mtime.unwrap_or_default().0) >= NEARLY
                };
                if changed {
                    let now = if entry.kind == Kind::Symlink {
                        size
                    } else {
                        meta.len()
                    };
                    since
                        .sum
                        .add(What::Changed, now, now as i64 - size as i64, entry.path);
                }
            }
        }
        Ok(Some(since))
    }

    /// The paths that differ between an older and a newer archive of one series, as each had them.
    fn sides(&self, old: At, new: At) -> Result<HashMap<i64, Sides>> {
        let mut out: HashMap<i64, Sides> = HashMap::new();
        if old.n == new.n {
            return Ok(out);
        }
        const SELECT: &str = "SELECT v.path, a.mode, v.attr, v.size, v.mtime, v.data, v.flags
             FROM version v CROSS JOIN attr a ON a.id = v.attr WHERE v.series = ?1";
        // Those that the newer one no longer has, and those that the older one did not have yet.
        for (at, range) in [
            (0, "v.last >= ?2 AND v.last < ?3 AND v.first <= ?2"),
            (1, "v.first > ?2 AND v.first <= ?3 AND v.last >= ?3"),
        ] {
            let mut q = self
                .db
                .prepare_cached(&format!("{SELECT} AND {range} ORDER BY v.id"))?;
            let mut rows = q.query(params![old.series, old.n, new.n])?;
            while let Some(r) = rows.next()? {
                let (path, side) = side(r)?;
                let partial = r.get::<_, i64>(6)? & PARTIAL != 0;
                out.entry(path).or_default()[at] = Some((side, partial));
            }
        }
        Ok(out)
    }

    /// Whether a path is below one of the folders that `known` says are inside.
    fn is_below(&self, path: i64, known: &mut HashMap<i64, bool>) -> Result<bool> {
        let parent: i64 = self
            .db
            .prepare_cached("SELECT parent FROM path WHERE id = ?")?
            .query_row([path], |r| r.get(0))?;
        if let Some(inside) = known.get(&parent) {
            return Ok(*inside);
        }
        let inside = parent != ROOT && self.is_below(parent, known)?;
        known.insert(parent, inside);
        Ok(inside)
    }
}
