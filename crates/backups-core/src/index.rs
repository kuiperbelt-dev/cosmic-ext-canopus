//! Answers from the index.

use std::collections::{HashMap, HashSet};

use rusqlite::{Connection, OpenFlags, OptionalExtension, Row, params};

use crate::adding::unpack;
use crate::store::{self, NEW, OPEN_LAST, PARTIAL, ROOT, Text};
use crate::{
    AppDirs, Archive, ArchiveId, ArchiveState, BackupPath, BackupTarget, Cancel, Changes,
    Difference, Direction, Entry, Error, Kind, Life, LifeChange, LifeEvent, LiveRoot, Location,
    Mark, Result, Series, SeriesId, Time, Version, Versions,
};

/// A read-only view of the index of one repository. Opening is cheap; open one per thread. It sees new archives as soon
/// as a [`Session`](crate::Session) has added them.
pub struct Index {
    pub(crate) db: Connection,
}

/// An indexed archive.
#[derive(Clone, Copy, Debug)]
pub(crate) struct At {
    pub series: i64,
    pub n: i64,
}

/// Archives of a series that are indexed, oldest first.
pub(crate) struct Line {
    pub archives: Vec<(i64, ArchiveId, Time)>,
    /// No older archive is still to be read.
    complete: bool,
}

impl Line {
    /// The oldest archive from `n` on.
    fn from(&self, n: i64) -> Option<usize> {
        let i = self.archives.partition_point(|a| a.0 < n);
        (i < self.archives.len()).then_some(i)
    }

    /// The newest archive up to `n`.
    pub(crate) fn up_to(&self, n: i64) -> Option<usize> {
        self.archives.partition_point(|a| a.0 <= n).checked_sub(1)
    }
}

/// A version with everything the index knows about it.
#[derive(Clone, Debug)]
pub(crate) struct Stored {
    pub id: i64,
    pub entry: Entry,
    pub attr: i64,
    pub first: i64,
    pub last: i64,
    pub partial: bool,
    pub damaged: bool,
    /// Ids of the contents, or what a symlink points to.
    pub data: Option<Vec<u8>>,
    pub piece: Option<i64>,
    /// The same for all names of one file.
    pub link: Option<i64>,
}

impl Stored {
    /// Still there in the newest archive that was read.
    pub fn is_open(&self) -> bool {
        self.last == OPEN_LAST
    }
}

/// What is right below a folder: versions, and the names of paths that have none, each with the id of its path.
type Children = (Vec<(i64, Stored)>, Vec<(i64, Vec<u8>)>);

/// Pieces of a file list, and where the entries in them start, as in `Adding::piece`.
pub(crate) type Place = (Vec<[u8; 32]>, usize);

/// The columns `stored` reads, for a query on `version v JOIN attr a ON a.id = v.attr`.
const COLUMNS: &str = "v.attr, v.flags, v.size, v.mtime, v.first, v.last, v.data, v.piece, a.mode, a.uid, a.gid, a.user, a.grp, v.link, v.id";

fn stored(r: &Row, path: BackupPath, at: usize) -> rusqlite::Result<Stored> {
    let mode: u32 = r.get(at + 8)?;
    let flags: i64 = r.get(at + 1)?;
    let data: Option<Vec<u8>> = r.get(at + 6)?;
    let link: Option<i64> = r.get(at + 13)?;
    let kind = kind(mode);
    let name = |i| -> rusqlite::Result<String> {
        Ok(String::from_utf8_lossy(&store::text(r, i)?).into_owned())
    };
    Ok(Stored {
        id: r.get(at + 14)?,
        entry: Entry {
            path,
            kind,
            size: r.get::<_, i64>(at + 2)? as u64,
            files: 0,
            mtime: Some(Time(r.get(at + 3)?)),
            mode,
            uid: r.get(at + 9)?,
            gid: r.get(at + 10)?,
            user: name(at + 11)?,
            group: name(at + 12)?,
            target: data
                .clone()
                .filter(|_| kind == Kind::Symlink)
                .map(BackupTarget),
            hard_link: link.is_some(),
        },
        attr: r.get(at)?,
        first: r.get(at + 4)?,
        last: r.get(at + 5)?,
        partial: flags & PARTIAL != 0,
        damaged: flags & store::DAMAGED != 0,
        data,
        piece: r.get(at + 7)?,
        link,
    })
}

fn kind(mode: u32) -> Kind {
    match mode & libc::S_IFMT {
        libc::S_IFDIR => Kind::Folder,
        libc::S_IFREG => Kind::File,
        libc::S_IFLNK => Kind::Symlink,
        _ => Kind::Other,
    }
}

/// A folder that is only the way to what was backed up.
fn way(path: BackupPath) -> Entry {
    Entry {
        path,
        kind: Kind::Folder,
        size: 0,
        files: 0,
        mtime: None,
        mode: libc::S_IFDIR | 0o755,
        uid: 0,
        gid: 0,
        user: String::new(),
        group: String::new(),
        target: None,
        hard_link: false,
    }
}

impl Index {
    /// `Error::NoIndex` when this repository was never read.
    pub fn open(dirs: &AppDirs, location: &Location) -> Result<Index> {
        let path = store::file(dirs, location);
        if !path.is_file() {
            return Err(Error::NoIndex);
        }
        // Reading a database that is being written to needs its shared-memory file, so not SQLITE_OPEN_READ_ONLY.
        let flags = OpenFlags::SQLITE_OPEN_READ_WRITE | OpenFlags::SQLITE_OPEN_NO_MUTEX;
        let db = Connection::open_with_flags(path, flags)?;
        db.busy_timeout(std::time::Duration::from_secs(5))?;
        db.execute_batch(
            "PRAGMA query_only=1; PRAGMA cache_size=-16000; PRAGMA mmap_size=1073741824;",
        )?;
        db.set_prepared_statement_cache_capacity(64);
        match store::edition(&db)? {
            Some(store::EDITION) => {}
            Some(e) if e > store::EDITION => return Err(Error::IndexNewer),
            _ => return Err(Error::NoIndex),
        }
        Ok(Index { db })
    }

    /// Newest activity first.
    pub fn series(&self) -> Result<Vec<Series>> {
        let mut q = self.db.prepare_cached(
            "SELECT s.id, s.label, s.host, count(*), max(a.time) FROM series s JOIN archive a ON a.series = s.id
             GROUP BY s.id ORDER BY max(a.time) DESC, s.id",
        )?;
        let rows = q.query_map([], |r| {
            Ok(Series {
                id: SeriesId(r.get(0)?),
                label: r.get(1)?,
                host: r.get(2)?,
                archives: r.get::<_, i64>(3)? as usize,
                newest: Time(r.get(4)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// The archives of a series, newest first, also those not indexed yet.
    pub fn archives(&self, series: SeriesId) -> Result<Vec<Archive>> {
        let mut q = self.db.prepare_cached(
            "SELECT id, name, series, time, host, user, n, failed FROM archive WHERE series = ? ORDER BY time DESC, name DESC",
        )?;
        let rows = q.query_map([series.0], archive)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn archive(&self, id: ArchiveId) -> Result<Archive> {
        self.db
            .prepare_cached(
                "SELECT id, name, series, time, host, user, n, failed FROM archive WHERE id = ?",
            )?
            .query_row([id.0], archive)
            .optional()?
            .ok_or(Error::NoSuchArchive(id))
    }

    pub(crate) fn at(&self, id: ArchiveId) -> Result<At> {
        self.db
            .prepare_cached("SELECT series, n FROM archive WHERE id = ? AND n IS NOT NULL")?
            .query_row([id.0], |r| {
                Ok(At {
                    series: r.get(0)?,
                    n: r.get(1)?,
                })
            })
            .optional()?
            .ok_or(Error::NoSuchArchive(id))
    }

    pub(crate) fn line(&self, series: SeriesId) -> Result<Line> {
        let mut q = self.db.prepare_cached(
            "SELECT n, id, time FROM archive WHERE series = ? AND n IS NOT NULL ORDER BY n",
        )?;
        let archives: Vec<(i64, ArchiveId, Time)> = q
            .query_map([series.0], |r| {
                Ok((r.get(0)?, ArchiveId(r.get(1)?), Time(r.get(2)?)))
            })?
            .collect::<rusqlite::Result<_>>()?;
        let older: i64 = self
            .db
            .prepare_cached("SELECT count(*) FROM archive WHERE series = ? AND n IS NULL AND NOT failed AND time <= ?")?
            .query_row(params![series.0, archives.first().map_or(i64::MAX, |a| a.2.0)], |r| r.get(0))?;
        Ok(Line {
            complete: older == 0 && !archives.is_empty(),
            archives,
        })
    }

    pub(crate) fn path_id(&self, path: &BackupPath) -> Result<Option<i64>> {
        let mut id = ROOT;
        for part in path.parts() {
            match self.child(id, part)? {
                Some(next) => id = next,
                None => return Ok(None),
            }
        }
        Ok(Some(id))
    }

    /// The id of a name in a folder.
    pub(crate) fn child(&self, folder: i64, name: &[u8]) -> Result<Option<i64>> {
        let mut q = self
            .db
            .prepare_cached("SELECT id FROM path WHERE parent = ? AND name = ?")?;
        Ok(q.query_row(params![folder, Text(name)], |r| r.get(0))
            .optional()?)
    }

    pub(crate) fn path_of(
        &self,
        id: i64,
        known: &mut HashMap<i64, BackupPath>,
    ) -> Result<BackupPath> {
        if id == ROOT {
            return Ok(BackupPath::root());
        }
        if let Some(path) = known.get(&id) {
            return Ok(path.clone());
        }
        let (parent, name) = self
            .db
            .prepare_cached("SELECT parent, name FROM path WHERE id = ?")?
            .query_row([id], |r| Ok((r.get(0)?, store::text(r, 1)?)))?;
        let path = self.path_of(parent, known)?.join(name);
        known.insert(id, path.clone());
        Ok(path)
    }

    /// Bytes and files below a folder at an archive: what the newest one holds, less what came since.
    fn held(&self, at: At, folder: i64) -> Result<(u64, u64)> {
        let (bytes, files): (i64, i64) = self
            .db
            .prepare_cached(
                "SELECT coalesce((SELECT bytes FROM total WHERE series = ?1 AND folder = ?2), 0)
                        - coalesce(sum(bytes), 0),
                        coalesce((SELECT files FROM total WHERE series = ?1 AND folder = ?2), 0)
                        - coalesce(sum(files), 0)
                 FROM change WHERE series = ?1 AND folder = ?2 AND n > ?3",
            )?
            .query_row([at.series, folder, at.n], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((bytes.max(0) as u64, files.max(0) as u64))
    }

    pub(crate) fn with_contents(&self, at: At, id: i64, mut entry: Entry) -> Result<Entry> {
        if entry.kind == Kind::Folder {
            (entry.size, entry.files) = self.held(at, id)?;
        }
        Ok(entry)
    }

    /// Whether a path without versions in this series is on the way to something at this archive.
    fn is_way(&self, at: At, id: i64) -> Result<Option<(u64, u64)>> {
        let own = self
            .db
            .prepare_cached("SELECT 1 FROM version WHERE path = ? AND series = ?")?
            .exists([id, at.series])?;
        let held = self.held(at, id)?;
        Ok((!own && held.1 > 0).then_some(held))
    }

    pub(crate) fn version_at(&self, at: At, id: i64, path: &BackupPath) -> Result<Option<Stored>> {
        Ok(self
            .db
            .prepare_cached(&format!(
                "SELECT {COLUMNS} FROM version v INDEXED BY version_path JOIN attr a ON a.id = v.attr
                 WHERE v.path = ? AND v.series = ? AND v.first <= ? AND v.last >= ? ORDER BY v.id DESC LIMIT 1"
            ))?
            .query_row([id, at.series, at.n, at.n], |r| stored(r, path.clone(), 0))
            .optional()?)
    }

    /// A path at an archive with everything known about it. `NoSuchPath` also for a folder that is only the way.
    pub(crate) fn stored_at(&self, at: At, path: &BackupPath) -> Result<(i64, Stored)> {
        let id = self.path_id(path)?.ok_or(Error::NoSuchPath)?;
        Ok((id, self.version_at(at, id, path)?.ok_or(Error::NoSuchPath)?))
    }

    /// The versions right below a folder at an archive, and the ids of paths there that have none.
    pub(crate) fn children(&self, at: At, folder: i64, path: &BackupPath) -> Result<Children> {
        let mut q = self.db.prepare_cached(&format!(
            "SELECT p.id, p.name, {COLUMNS} FROM path p
             LEFT JOIN version v INDEXED BY version_path ON v.path = p.id AND v.series = ?2 AND v.first <= ?3 AND v.last >= ?3
             LEFT JOIN attr a ON a.id = v.attr WHERE p.parent = ?1 ORDER BY p.id, v.id"
        ))?;
        let (mut there, mut bare): (Vec<(i64, Stored)>, Vec<_>) = Default::default();
        let mut rows = q.query([folder, at.series, at.n])?;
        while let Some(r) = rows.next()? {
            let id: i64 = r.get(0)?;
            let name = store::text(r, 1)?;
            if r.get::<_, Option<i64>>(2)?.is_none() {
                bare.push((id, name));
                continue;
            }
            if there.last().is_some_and(|l| l.0 == id) {
                there.pop();
            }
            there.push((id, stored(r, path.join(name), 2)?));
        }
        Ok((there, bare))
    }

    /// The id of a folder that is only the way to something at an archive.
    pub(crate) fn way_id(&self, at: At, path: &BackupPath) -> Result<Option<i64>> {
        let Some(id) = self.path_id(path)? else {
            return Ok(None);
        };
        Ok(self.is_way(at, id)?.map(|_| id))
    }

    /// The id of a folder that is there at an archive.
    fn folder(&self, at: At, path: &BackupPath) -> Result<i64> {
        let id = self.path_id(path)?.ok_or(Error::NoSuchPath)?;
        if id == ROOT {
            return Ok(id);
        }
        let there = match self.version_at(at, id, path)? {
            Some(v) => v.entry.kind == Kind::Folder,
            None => self.is_way(at, id)?.is_some(),
        };
        if there {
            Ok(id)
        } else {
            Err(Error::NoSuchPath)
        }
    }

    /// What is in a folder: folders first, then by name. `NoSuchPath` when the archive has no such folder.
    pub fn list(&self, archive: ArchiveId, folder: &BackupPath) -> Result<Vec<Entry>> {
        let _same = self.db.unchecked_transaction()?;
        let at = self.at(archive)?;
        let (there, bare) = self.children(at, self.folder(at, folder)?, folder)?;
        let mut out = Vec::with_capacity(there.len());
        for (id, v) in there {
            out.push(self.with_contents(at, id, v.entry)?);
        }
        for (id, name) in bare {
            if let Some((size, files)) = self.is_way(at, id)? {
                let entry = way(folder.join(name));
                out.push(Entry {
                    size,
                    files,
                    ..entry
                });
            }
        }
        out.sort_by_cached_key(|e| {
            (
                e.kind != Kind::Folder,
                String::from_utf8_lossy(e.name()).to_lowercase(),
                e.name().to_vec(),
            )
        });
        Ok(out)
    }

    /// The folders that an archive was made of: on each way down, the first that is in the archive itself.
    pub fn roots(&self, archive: ArchiveId) -> Result<Vec<BackupPath>> {
        let mut roots = Vec::new();
        let mut ways = vec![BackupPath::root()];
        while let Some(way) = ways.pop() {
            for entry in self.list(archive, &way)? {
                match (entry.kind, entry.mtime) {
                    (Kind::Folder, None) => ways.push(entry.path),
                    (Kind::Folder, Some(_)) => roots.push(entry.path),
                    _ => {}
                }
            }
        }
        roots.sort_by_key(|a| a.to_path());
        Ok(roots)
    }

    /// One entry.
    pub fn entry(&self, archive: ArchiveId, path: &BackupPath) -> Result<Entry> {
        let _same = self.db.unchecked_transaction()?;
        let at = self.at(archive)?;
        let id = self.path_id(path)?.ok_or(Error::NoSuchPath)?;
        match self.version_at(at, id, path)? {
            Some(v) => self.with_contents(at, id, v.entry),
            None if id == ROOT => self.with_contents(at, id, way(path.clone())),
            None => {
                let (size, files) = self.is_way(at, id)?.ok_or(Error::NoSuchPath)?;
                Ok(Entry {
                    size,
                    files,
                    ..way(path.clone())
                })
            }
        }
    }

    /// Entries of a folder and the disk now, in the order of `list`, then what is only on the disk. Folders are compared
    /// by themselves only. Touches one folder of the disk.
    pub fn compare_now(
        &self,
        archive: ArchiveId,
        folder: &BackupPath,
        root: &LiveRoot,
    ) -> Result<Vec<(Entry, Difference)>> {
        let listed = self.list(archive, folder)?;
        Ok(root.compare_folder(folder, listed))
    }

    /// Whether anything below a folder differs from the disk now. Stops at the first difference, but reads the whole
    /// folder on the disk when there is none, so call it from a background thread, one visible row at a time.
    pub fn compare_folder_deep(
        &self,
        archive: ArchiveId,
        folder: &BackupPath,
        root: &LiveRoot,
        cancel: &Cancel,
    ) -> Result<Difference> {
        let own = root.compare(&self.entry(archive, folder)?);
        if own != Difference::Same {
            return Ok(own);
        }
        let mut todo = vec![folder.clone()];
        while let Some(folder) = todo.pop() {
            if cancel.is_canceled() {
                return Err(Error::Canceled);
            }
            for (entry, difference) in self.compare_now(archive, &folder, root)? {
                match difference {
                    Difference::Same if entry.kind == Kind::Folder => todo.push(entry.path),
                    Difference::Same => {}
                    Difference::Unreadable => return Ok(Difference::Unreadable),
                    _ => return Ok(Difference::ChangedSince),
                }
            }
        }
        Ok(Difference::Same)
    }

    /// The timeline of a folder: one mark per archive of the series, newest first. Also takes the path of a file.
    pub fn marks(&self, series: SeriesId, path: &BackupPath) -> Result<Vec<Mark>> {
        let _same = self.db.unchecked_transaction()?;
        let line = self.line(series)?;
        let mut counted: HashMap<i64, Changes> = HashMap::new();
        if let Some(id) = self.path_id(path)? {
            let mut q = self.db.prepare_cached(
                "SELECT n, added, changed, deleted, folders FROM change WHERE series = ? AND folder = ?",
            )?;
            let mut rows = q.query([series.0, id])?;
            while let Some(r) = rows.next()? {
                let changes = Changes::Counted {
                    added: r.get(1)?,
                    changed: r.get(2)?,
                    deleted: r.get(3)?,
                    folders: r.get(4)?,
                };
                counted.insert(r.get(0)?, changes);
            }
            if !path.is_root() {
                self.own_changes(series, id, path, &line, &mut counted)?;
            }
        }
        const NOTHING: Changes = Changes::Counted {
            added: 0,
            changed: 0,
            deleted: 0,
            folders: 0,
        };
        let all = self.archives(series)?;
        let ready: HashMap<ArchiveId, i64> = line.archives.iter().map(|a| (a.1, a.0)).collect();
        let mut out = Vec::with_capacity(all.len());
        for (i, a) in all.iter().enumerate() {
            // One that cannot be read is passed over, as if it was not there.
            let before = all[i + 1..]
                .iter()
                .find(|b| b.state != ArchiveState::Failed);
            let changes = match (ready.get(&a.id), before) {
                (None, _) => Changes::Unknown,
                (Some(_), None) => Changes::Oldest,
                (Some(_), Some(b)) if b.state == ArchiveState::Waiting => Changes::Unknown,
                (Some(n), _) => counted.get(n).copied().unwrap_or(NOTHING),
            };
            out.push(Mark {
                archive: a.id,
                time: a.time,
                changes,
            });
        }
        Ok(out)
    }

    /// Adds what happened to the path itself: a file, or a folder that came or went.
    fn own_changes(
        &self,
        series: SeriesId,
        id: i64,
        path: &BackupPath,
        line: &Line,
        into: &mut HashMap<i64, Changes>,
    ) -> Result<()> {
        for e in self.life_of(series, id, path, line)? {
            let folder = e.entry.kind == Kind::Folder;
            let one = match e.what {
                LifeChange::AlreadyThere => continue,
                LifeChange::Touched if folder => continue,
                _ if folder => (0, 0, 0, 1),
                LifeChange::Added => (1, 0, 0, 0),
                LifeChange::Deleted => (0, 0, 1, 0),
                _ => (0, 1, 0, 0),
            };
            let Some(n) = line.archives.iter().find(|a| a.1 == e.archive).map(|a| a.0) else {
                continue;
            };
            let sum = into.entry(n).or_insert(Changes::Counted {
                added: 0,
                changed: 0,
                deleted: 0,
                folders: 0,
            });
            if let Changes::Counted {
                added,
                changed,
                deleted,
                folders,
            } = sum
            {
                *added += one.0;
                *changed += one.1;
                *deleted += one.2;
                *folders += one.3;
            }
        }
        Ok(())
    }

    /// The next archive, going Earlier or Later from `from`, that looks different from the archive on screen: Earlier
    /// goes to the archive just before the change that `from` shows, Later to the next one with a change.
    pub fn step(
        &self,
        from: ArchiveId,
        folder: &BackupPath,
        direction: Direction,
    ) -> Result<Option<ArchiveId>> {
        let series = self.archive(from)?.series;
        let marks: Vec<Mark> = self.marks(series, folder)?;
        let Some(here) = marks.iter().position(|m| m.archive == from) else {
            return Ok(None);
        };
        let indexed = |m: &&Mark| self.at(m.archive).is_ok();
        Ok(match direction {
            Direction::Earlier => {
                let changed = marks[here..]
                    .iter()
                    .position(|m| m.changes.any())
                    .map(|i| here + i);
                changed.and_then(|i| marks[i + 1..].iter().find(indexed))
            }
            Direction::Later => marks[..here]
                .iter()
                .rev()
                .filter(indexed)
                .find(|m| m.changes.any()),
        }
        .map(|m| m.archive))
    }

    /// All versions of a path, oldest first, with neighbors that are the same put together.
    pub(crate) fn all_versions(
        &self,
        series: SeriesId,
        id: i64,
        path: &BackupPath,
        line: &Line,
    ) -> Result<Vec<Stored>> {
        let mut q = self.db.prepare_cached(&format!(
            "SELECT {COLUMNS} FROM version v INDEXED BY version_path JOIN attr a ON a.id = v.attr
             WHERE v.path = ? AND v.series = ? ORDER BY v.first, v.id"
        ))?;
        let rows = q.query_map([id, series.0], |r| stored(r, path.clone(), 0))?;
        let mut out: Vec<Stored> = Vec::new();
        for v in rows {
            let mut v = v?;
            // From open ends and removed archives to the ones that are there.
            let (Some(first), Some(last)) = (line.from(v.first), line.up_to(v.last)) else {
                continue;
            };
            if first > last {
                continue;
            }
            (v.first, v.last) = (first as i64, last as i64);
            if let Some(before) = out.last_mut() {
                let next_to = v.first <= before.last + 1;
                let same = before.attr == v.attr
                    && before.entry.size == v.entry.size
                    && before.entry.mtime == v.entry.mtime
                    && before.data == v.data;
                if next_to && same {
                    before.last = before.last.max(v.last);
                    continue;
                }
            }
            out.push(v);
        }
        Ok(out)
    }

    /// The versions of one path. Empty when no indexed archive has it.
    pub fn versions(&self, series: SeriesId, path: &BackupPath) -> Result<Versions> {
        let _same = self.db.unchecked_transaction()?;
        let line = self.line(series)?;
        let Some(id) = self.path_id(path)? else {
            return Ok(Versions {
                versions: Vec::new(),
                complete: line.complete,
            });
        };
        let all = self.all_versions(series, id, path, &line)?;
        let mut versions: Vec<Version> = Vec::with_capacity(all.len());
        for (i, v) in all.iter().enumerate() {
            let (first, last) = (
                line.archives[v.first as usize],
                line.archives[v.last as usize],
            );
            let at = At {
                series: series.0,
                n: last.0,
            };
            versions.push(Version {
                entry: self.with_contents(at, id, v.entry.clone())?,
                first: first.1,
                first_time: first.2,
                last: last.1,
                last_time: last.2,
                archives: (v.last - v.first + 1) as u32,
                same_contents: i.checked_sub(1).and_then(|b| same_contents(&all[b], v)),
            });
        }
        versions.reverse();
        Ok(Versions {
            versions,
            complete: line.complete,
        })
    }

    /// Added, changed, deleted: one path through time.
    pub fn life(&self, series: SeriesId, path: &BackupPath) -> Result<Life> {
        let _same = self.db.unchecked_transaction()?;
        let line = self.line(series)?;
        let events = match self.path_id(path)? {
            Some(id) => self.life_of(series, id, path, &line)?,
            None => Vec::new(),
        };
        Ok(Life {
            events,
            complete: line.complete,
        })
    }

    fn life_of(
        &self,
        series: SeriesId,
        id: i64,
        path: &BackupPath,
        line: &Line,
    ) -> Result<Vec<LifeEvent>> {
        let all = self.all_versions(series, id, path, line)?;
        let mut events = Vec::new();
        let mut event = |at: i64, what: LifeChange, entry: &Entry| {
            let (_, archive, time) = line.archives[at as usize];
            events.push(LifeEvent {
                archive,
                time,
                what,
                entry: entry.clone(),
            });
        };
        for (i, v) in all.iter().enumerate() {
            let what = match i.checked_sub(1).map(|b| &all[b]) {
                None if v.first == 0 => LifeChange::AlreadyThere,
                None => LifeChange::Added,
                Some(before) if before.last + 1 < v.first => LifeChange::Added,
                Some(before) if before.entry.kind != v.entry.kind => LifeChange::Replaced,
                Some(before) => match same_contents(before, v) {
                    // Not known: only what `borg list` prints is there, so a new size or time stands for new contents.
                    None if before.entry.mtime == v.entry.mtime
                        && before.entry.size == v.entry.size =>
                    {
                        LifeChange::Permissions
                    }
                    Some(true) if before.entry.mtime == v.entry.mtime => LifeChange::Permissions,
                    Some(true) => LifeChange::Touched,
                    _ => LifeChange::Changed,
                },
            };
            event(v.first, what, &v.entry);
            let next = all
                .get(i + 1)
                .map_or(line.archives.len() as i64, |n| n.first);
            if v.last + 1 < next {
                event(v.last + 1, LifeChange::Deleted, &v.entry);
            }
        }
        Ok(events)
    }

    /// Where the entries of these versions are in the file list of the newest archive, for those that it has.
    pub(crate) fn newest_places(
        &self,
        series: i64,
        versions: &HashSet<i64>,
    ) -> Result<HashMap<i64, Place>> {
        let mut out = HashMap::new();
        let mut q = self.db.prepare_cached(
            "SELECT chunk, start, versions FROM edge WHERE series = ? AND side = ? AND chunk IS NOT NULL AND start >= 0",
        )?;
        let mut rows = q.query([series, NEW])?;
        while let Some(r) = rows.next()? {
            let (chunk, start): ([u8; 32], i64) = (r.get(0)?, r.get(1)?);
            let here = unpack(r.get_ref(2)?.as_blob().unwrap_or_default());
            for v in here.into_iter().filter(|v| versions.contains(v)) {
                out.insert(v, (vec![chunk], start as usize));
            }
        }
        Ok(out)
    }

    /// The pieces of the file list that hold an entry, and where it is in them.
    pub(crate) fn piece(&self, id: i64) -> Result<Place> {
        let (chunks, start): (Vec<u8>, i64) = self
            .db
            .prepare_cached("SELECT chunks, start FROM piece WHERE id = ?")?
            .query_row([id], |r| Ok((r.get(0)?, r.get(1)?)))?;
        Ok((chunks.as_chunks::<32>().0.to_vec(), start as usize))
    }

    /// Whether an entry has extended attributes, access lists, flags or a device number.
    pub(crate) fn has_extra(&self, v: &Stored) -> Result<bool> {
        let extra = "SELECT length(extra) > 0 FROM attr WHERE id = ?";
        Ok(self.db.query_row(extra, [v.attr], |r| r.get(0))?)
    }

    /// How many files, and how many bytes of them, only this archive has: what deleting it loses. Folders are not
    /// counted. Those of `going` count as gone already. `Ok(None)` while it or a neighbor in its series is not indexed.
    pub fn only_here(&self, archive: ArchiveId, going: &[ArchiveId]) -> Result<Option<(u64, u64)>> {
        let _same = self.db.unchecked_transaction()?;
        let mut all = self.archives(self.archive(archive)?.series)?;
        all.retain(|a| a.id == archive || !going.contains(&a.id));
        let Some(i) = all.iter().position(|a| a.id == archive) else {
            return Ok(None);
        };
        // Newest first. The number of an indexed neighbor, `Some(None)` where there is none, `None` when not indexed.
        let number = |i: Option<usize>| -> Result<Option<Option<i64>>> {
            Ok(match i.and_then(|i| all.get(i)) {
                Some(a) if a.state == ArchiveState::Ready => Some(Some(self.at(a.id)?.n)),
                Some(_) => None,
                None => Some(None),
            })
        };
        let (Some(older), Some(newer)) = (number(Some(i + 1))?, number(i.checked_sub(1))?) else {
            return Ok(None);
        };
        if all[i].state != ArchiveState::Ready {
            return Ok(None);
        }
        let at = self.at(archive)?;
        let mut left = Vec::with_capacity(all.len());
        for a in &all {
            if a.id != archive && a.state == ArchiveState::Ready {
                left.push(self.at(a.id)?.n.to_string());
            }
        }
        let left = left.join(",");
        // A version is one file in a run of archives. It goes when no neighbor is in its run, and no other run of the
        // same path that lasts has the same contents.
        let sql = format!(
            "SELECT count(*), coalesce(sum(v.size), 0) FROM version v JOIN attr a ON a.id = v.attr
            WHERE v.series = ?1 AND v.first <= ?2 AND v.last >= ?2 AND (?3 IS NULL OR v.first > ?3)
              AND (?4 IS NULL OR v.last < ?4) AND (a.mode & ?5) != ?6
              AND NOT EXISTS (SELECT 1 FROM version o INDEXED BY version_path JOIN attr b ON b.id = o.attr
                WHERE o.path = v.path AND o.series = v.series AND o.id != v.id AND (b.mode & ?5) = (a.mode & ?5)
                  AND o.size = v.size
                  AND CASE WHEN (o.flags | v.flags) & ?7 THEN o.mtime = v.mtime ELSE o.data IS v.data END
                  AND EXISTS (SELECT 1 FROM archive s
                    WHERE s.series = v.series AND s.n BETWEEN o.first AND o.last AND s.n IN ({left})))"
        );
        let values = params![
            at.series,
            at.n,
            older,
            newer,
            libc::S_IFMT,
            libc::S_IFDIR,
            PARTIAL
        ];
        let (files, bytes) = self.db.query_row(&sql, values, |r| {
            Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?))
        })?;
        Ok(Some((files as u64, bytes as u64)))
    }

    /// How many names there are, and the size of the index file.
    pub fn size(&self) -> Result<(u64, u64)> {
        let count = |sql: &str| self.db.query_row(sql, [], |r| r.get::<_, i64>(0));
        let paths = count("SELECT count(*) FROM path")?;
        let pages = count("PRAGMA page_count")? * count("PRAGMA page_size")?;
        Ok((paths as u64, pages as u64))
    }

    /// Holds one state of the index over several questions.
    pub(crate) fn steady(&self) -> Result<rusqlite::Transaction<'_>> {
        Ok(self.db.unchecked_transaction()?)
    }
}

fn archive(r: &Row) -> rusqlite::Result<Archive> {
    let (n, failed): (Option<i64>, bool) = (r.get(6)?, r.get(7)?);
    Ok(Archive {
        id: ArchiveId(r.get(0)?),
        name: r.get(1)?,
        series: SeriesId(r.get(2)?),
        time: Time(r.get(3)?),
        host: r.get(4)?,
        user: r.get(5)?,
        state: match (n, failed) {
            (Some(_), _) => ArchiveState::Ready,
            (None, true) => ArchiveState::Failed,
            (None, false) => ArchiveState::Waiting,
        },
    })
}

/// `None` when the contents of one of them are not known.
fn same_contents(a: &Stored, b: &Stored) -> Option<bool> {
    if a.entry.kind != b.entry.kind || a.entry.size != b.entry.size {
        return Some(false);
    }
    match a.entry.kind {
        Kind::File if a.partial || b.partial => None,
        _ => Some(a.data == b.data),
    }
}
