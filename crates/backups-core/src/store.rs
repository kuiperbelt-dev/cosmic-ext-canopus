//! The index file and everything that writes to it.
//!
//! Each archive has a number `n` in its series; a later one has a higher number. A version of a file has the numbers of
//! the first and last archive that have it. While archives are added at an end, versions that are still there at that end
//! are left open ([`OPEN_FIRST`], [`OPEN_LAST`]), so an archive costs only what differs from its neighbor.
//!
//! For both ends the index also keeps the pieces of that archive's file list and which versions came from each. The next
//! archive shares most pieces with its neighbor, and those are neither fetched nor read again.

use std::collections::HashMap;
use std::os::fd::AsRawFd;
use std::path::{Path, PathBuf};

use rusqlite::types::ValueRef;
use rusqlite::{Connection, OptionalExtension, params};
use sha2::{Digest, Sha256};

use crate::adding::Adding;
use crate::changes::prune;
use crate::link::ChunkId;
use crate::pack::Item;
use crate::{AppDirs, ArchiveId, Error, Location, Result, SeriesId, Time};

/// Raise this when the tables change, or when an older index may be wrong: an index of an earlier edition is deleted and
/// built again. One of a later edition is left alone.
pub(crate) const EDITION: i64 = 4;

pub(crate) const OPEN_FIRST: i64 = 0;
pub(crate) const OPEN_LAST: i64 = (1 << 23) - 1;
/// Number of the archive that is indexed first. The others are counted from here.
pub(crate) const START: i64 = 1 << 22;

/// `edge.side`: the oldest and the newest indexed archive.
pub(crate) const OLD: i64 = 0;
pub(crate) const NEW: i64 = 1;

/// `edge.start` of a stretch that is no piece of a file list. Anything below zero says that no entry can be read there:
/// `forget_versions` uses the numbers below this one.
pub(crate) const NO_PLACE: i64 = -1;

/// The id of the top folder. It has no row.
pub(crate) const ROOT: i64 = 0;

/// Bits of `version.flags`.
/// Pieces of the contents were lost and replaced by zeros.
pub(crate) const DAMAGED: i64 = 1;
/// Read with the plain command, which does not tell the ids of the contents or the attributes.
pub(crate) const PARTIAL: i64 = 2;

const TABLES: &str = "
CREATE TABLE info(name TEXT PRIMARY KEY, value) WITHOUT ROWID;
CREATE TABLE series(id INTEGER PRIMARY KEY, host TEXT NOT NULL, label TEXT NOT NULL, UNIQUE(host, label));
-- n is NULL until the archive is indexed. list is a digest of the ids of its file list.
CREATE TABLE archive(id BLOB PRIMARY KEY, series INTEGER NOT NULL, n INTEGER, name TEXT NOT NULL, time INTEGER NOT NULL,
                     host TEXT NOT NULL, user TEXT NOT NULL, failed INTEGER NOT NULL DEFAULT 0, list BLOB) WITHOUT ROWID;
CREATE UNIQUE INDEX archive_n ON archive(series, n) WHERE n IS NOT NULL;
CREATE TABLE path(id INTEGER PRIMARY KEY, parent INTEGER NOT NULL, name TEXT NOT NULL);
CREATE UNIQUE INDEX path_name ON path(parent, name);
CREATE TABLE attr(id INTEGER PRIMARY KEY, mode INTEGER NOT NULL, uid INTEGER NOT NULL, gid INTEGER NOT NULL,
                  user TEXT NOT NULL, grp TEXT NOT NULL, extra BLOB NOT NULL, UNIQUE(mode, uid, gid, user, grp, extra));
-- data: the ids of the contents, 32 bytes each, or what a symlink points to. piece: where borg's own entry is,
-- unless the version is in a stretch of the newest edge, which tells it then.
-- link: for a file with several names, the path that all of them share; NULL for others.
CREATE TABLE version(id INTEGER PRIMARY KEY AUTOINCREMENT, series INTEGER NOT NULL, path INTEGER NOT NULL,
                     attr INTEGER NOT NULL, flags INTEGER NOT NULL, size INTEGER NOT NULL, mtime INTEGER NOT NULL,
                     first INTEGER NOT NULL, last INTEGER NOT NULL, piece INTEGER, link INTEGER,
                     data BLOB);
-- What asks for the versions of a path names this index: sqlite would rather take `version_first` or `version_last`, which
-- have millions of rows to go through.
CREATE INDEX version_path ON version(path, series);
CREATE TABLE piece(id INTEGER PRIMARY KEY, chunks BLOB NOT NULL, start INTEGER NOT NULL, UNIQUE(chunks, start));
-- The file lists of the oldest (side 0) and newest (side 1) indexed archive. chunk is NULL for the entries that lie
-- across two pieces.
CREATE TABLE edge(series INTEGER NOT NULL, side INTEGER NOT NULL, chunk BLOB, start INTEGER NOT NULL, head BLOB NOT NULL,
                  rest BLOB NOT NULL, versions BLOB NOT NULL);
CREATE INDEX edge_side ON edge(series, side);
-- The number of the archive each edge is from; it stays when that archive is removed.
CREATE TABLE edge_n(series INTEGER NOT NULL, side INTEGER NOT NULL, n INTEGER NOT NULL, PRIMARY KEY(series, side))
    WITHOUT ROWID;
-- What changed below a folder in archive n since the archive before it.
CREATE TABLE change(series INTEGER NOT NULL, folder INTEGER NOT NULL, n INTEGER NOT NULL, added INTEGER NOT NULL,
                    changed INTEGER NOT NULL, deleted INTEGER NOT NULL, folders INTEGER NOT NULL, bytes INTEGER NOT NULL,
                    files INTEGER NOT NULL, PRIMARY KEY(series, folder, n)) WITHOUT ROWID;
-- What a folder holds in the newest indexed archive.
CREATE TABLE total(series INTEGER NOT NULL, folder INTEGER NOT NULL, bytes INTEGER NOT NULL, files INTEGER NOT NULL,
                   PRIMARY KEY(series, folder)) WITHOUT ROWID;
";

/// What an index may lack and get at its next opening, without being built again.
const INDEXES: &str = "
CREATE INDEX IF NOT EXISTS version_first ON version(series, first);
CREATE INDEX IF NOT EXISTS version_last ON version(series, last);
";

/// One entry of an archive on its way into the index.
#[derive(Debug)]
pub(crate) struct Row<'a> {
    pub path: &'a [u8],
    pub mode: u32,
    pub uid: u32,
    pub gid: u32,
    pub user: &'a [u8],
    pub group: &'a [u8],
    pub size: u64,
    pub mtime: i64,
    /// Ids of the contents, or what a symlink points to.
    pub data: Option<&'a [u8]>,
    /// The other name of the same file that has the contents.
    pub first_name: Option<&'a [u8]>,
    pub hard_link: bool,
    pub damaged: bool,
    pub extra: &'a [u8],
    /// Whether everything is known, or only what `borg list` prints.
    pub whole: bool,
}

impl<'a> Row<'a> {
    pub fn of(item: &'a Item<'a>) -> Row<'a> {
        let symlink = item.mode & libc::S_IFMT == libc::S_IFLNK;
        let first_name = if symlink { None } else { item.source };
        Row {
            path: item.path,
            mode: item.mode,
            uid: item.uid,
            gid: item.gid,
            user: item.user,
            group: item.group,
            size: item.size.unwrap_or(item.chunk_bytes),
            mtime: item.mtime,
            data: if symlink {
                item.source
            } else {
                item.chunks.as_deref()
            },
            first_name,
            hard_link: first_name.is_some() || item.hard_link_first,
            damaged: item.damaged,
            extra: &item.extra,
            whole: true,
        }
    }
}

pub(crate) fn is_folder(mode: u32) -> bool {
    mode & libc::S_IFMT == libc::S_IFDIR
}

pub(crate) fn sql(e: rusqlite::Error) -> Error {
    Error::Index(e.to_string())
}

impl From<rusqlite::Error> for Error {
    fn from(e: rusqlite::Error) -> Self {
        sql(e)
    }
}

/// The folder of one repository's index.
pub(crate) fn folder(dirs: &AppDirs, location: &Location) -> PathBuf {
    dirs.data.join("index").join(location.key())
}

pub(crate) fn file(dirs: &AppDirs, location: &Location) -> PathBuf {
    folder(dirs, location).join("index.sqlite")
}

/// The edition of an index, or `None` when the file is no index at all: empty, broken or something else. An error says
/// nothing about the file, which may well be read the next time.
pub(crate) fn edition(db: &Connection) -> Result<Option<i64>> {
    use rusqlite::ErrorCode::{DatabaseCorrupt, NotADatabase};
    let read = || {
        let sql = "SELECT 1 FROM sqlite_schema WHERE type = 'table' AND name = 'info'";
        if !db.prepare(sql)?.exists([])? {
            return Ok(None);
        }
        let sql = "SELECT value FROM info WHERE name = 'edition'";
        db.query_row(sql, [], |r| r.get(0)).optional()
    };
    match read() {
        Err(rusqlite::Error::InvalidColumnType(..)) => Ok(None),
        Err(e) if matches!(e.sqlite_error_code(), Some(DatabaseCorrupt | NotADatabase)) => Ok(None),
        read => Ok(read?),
    }
}

/// Bytes as SQLite text, kept as they are also when they are not UTF-8.
pub(crate) struct Text<'a>(pub &'a [u8]);

impl rusqlite::ToSql for Text<'_> {
    fn to_sql(&self) -> rusqlite::Result<rusqlite::types::ToSqlOutput<'_>> {
        Ok(rusqlite::types::ToSqlOutput::Borrowed(ValueRef::Text(
            self.0,
        )))
    }
}

pub(crate) fn text(row: &rusqlite::Row, i: usize) -> rusqlite::Result<Vec<u8>> {
    Ok(match row.get_ref(i)? {
        ValueRef::Text(t) | ValueRef::Blob(t) => t.to_vec(),
        _ => Vec::new(),
    })
}

/// The index, open for writing. Only one at a time, over all processes.
pub(crate) struct Store {
    pub db: Connection,
    _lock: std::fs::File,
    join: Option<Join>,
}

/// Archives whose names start with `ours` belong to the series of `host` and `label`.
#[derive(Clone, Debug)]
pub(crate) struct Join {
    pub ours: String,
    pub host: String,
    pub label: String,
}

/// An archive as the index knows it.
#[derive(Clone, Debug)]
pub(crate) struct Known {
    pub id: ArchiveId,
    pub series: SeriesId,
    pub n: Option<i64>,
    pub name: String,
    pub time: Time,
}

impl Store {
    /// Opens or makes the index. `Ok(None)` while another process writes to it.
    pub fn open(dirs: &AppDirs, location: &Location) -> Result<Option<Store>> {
        use std::os::unix::fs::OpenOptionsExt;
        let folder = folder(dirs, location);
        crate::exec::private_dir(&folder)?;
        let private = |path: &Path| {
            std::fs::OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .mode(0o600)
                .open(path)
        };
        let lock = private(&folder.join("writer.lock"))?;
        // SAFETY: the descriptor is open.
        if unsafe { libc::flock(lock.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Ok(None);
        }
        let path = file(dirs, location);
        let empty = private(&path)?.metadata()?.len() == 0;
        let mut db = Self::connect(&path)?;
        let found = edition(&db)?;
        if found.is_some_and(|e| e > EDITION) {
            return Err(Error::IndexNewer);
        }
        if found != Some(EDITION) {
            // A file that is empty is not deleted: whoever looks in just now would lose it under their feet.
            if !empty {
                drop(db);
                Self::delete(&path)?;
                private(&path)?;
                db = Self::connect(&path)?;
            }
            let t = db.transaction()?;
            t.execute_batch(TABLES)?;
            t.execute("INSERT INTO info VALUES('edition', ?)", [EDITION])?;
            t.commit()?;
        }
        db.execute_batch(INDEXES)?;
        Ok(Some(Store {
            db,
            _lock: lock,
            join: None,
        }))
    }

    fn connect(path: &Path) -> Result<Connection> {
        let db = Connection::open(path)?;
        // A broken file is found here, before anything relies on it.
        let _ = db.query_row("PRAGMA journal_mode=WAL", [], |_| Ok(()));
        db.execute_batch(
            "PRAGMA synchronous=NORMAL; PRAGMA cache_size=-32000; PRAGMA journal_size_limit=4000000;
             PRAGMA temp_store=FILE;",
        )
        .ok();
        db.set_prepared_statement_cache_capacity(64);
        Ok(db)
    }

    fn delete(path: &Path) -> Result<()> {
        for end in ["", "-wal", "-shm"] {
            let mut name = path.as_os_str().to_owned();
            name.push(end);
            match std::fs::remove_file(&name) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
                _ => {}
            }
        }
        Ok(())
    }

    /// Puts the archives of `join` into its series, those added from now on and those that are in another one already.
    /// The latter are read again.
    pub fn join(&mut self, join: Option<Join>) -> Result<()> {
        self.join = join;
        let Some(join) = self.join.clone() else {
            return Ok(());
        };
        let target: Option<i64> = self
            .db
            .query_row(
                "SELECT id FROM series WHERE host = ? AND label = ?",
                [&join.host, &join.label],
                |r| r.get(0),
            )
            .optional()?;
        let apart: Vec<Known> = self
            .known()?
            .into_iter()
            .filter(|k| k.name.starts_with(&join.ours) && Some(k.series.0) != target)
            .collect();
        if apart.is_empty() {
            return Ok(());
        }
        let mut old: Vec<SeriesId> = apart.iter().map(|k| k.series).collect();
        old.sort();
        old.dedup();
        for series in old {
            self.restart(series)?;
        }
        let t = self.db.transaction()?;
        t.execute(
            "INSERT OR IGNORE INTO series(host, label) VALUES(?, ?)",
            [&join.host, &join.label],
        )?;
        for k in apart {
            t.execute(
                "UPDATE archive SET series = (SELECT id FROM series WHERE host = ? AND label = ?) WHERE id = ?",
                params![join.host, join.label, k.id.0],
            )?;
        }
        t.execute(
            "DELETE FROM series WHERE id NOT IN (SELECT series FROM archive)",
            [],
        )?;
        t.commit()?;
        Ok(())
    }

    /// Empties the index when it belongs to another repository, one that is now at the same address.
    pub fn belongs_to(&mut self, repository: &str) -> Result<()> {
        let known: Option<String> = self
            .db
            .query_row(
                "SELECT value FROM info WHERE name = 'repository'",
                [],
                |r| r.get(0),
            )
            .optional()?;
        if known.as_deref() == Some(repository) {
            return Ok(());
        }
        let t = self.db.transaction()?;
        if known.is_some() {
            for table in [
                "series", "archive", "path", "attr", "version", "piece", "edge", "edge_n",
                "change", "total",
            ] {
                t.execute(&format!("DELETE FROM {table}"), [])?;
            }
        }
        t.execute(
            "INSERT OR REPLACE INTO info VALUES('repository', ?)",
            [repository],
        )?;
        t.commit()?;
        Ok(())
    }

    pub fn known(&self) -> Result<Vec<Known>> {
        let mut q = self
            .db
            .prepare("SELECT id, series, n, name, time FROM archive ORDER BY time, name")?;
        let rows = q.query_map([], |r| {
            Ok(Known {
                id: ArchiveId(r.get(0)?),
                series: SeriesId(r.get(1)?),
                n: r.get(2)?,
                name: r.get(3)?,
                time: Time(r.get(4)?),
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    /// Adds an archive that is still to be read.
    pub fn add(
        &mut self,
        id: ArchiveId,
        name: &str,
        time: Time,
        host: &str,
        user: &str,
        list: Option<&[u8]>,
    ) -> Result<()> {
        let (host, label) = match &self.join {
            Some(join) if name.starts_with(&join.ours) => (join.host.as_str(), join.label.clone()),
            _ => (host, label(name)),
        };
        self.db.execute(
            "INSERT OR IGNORE INTO series(host, label) VALUES(?, ?)",
            params![host, label],
        )?;
        self.db.execute(
            "INSERT INTO archive(id, series, name, time, host, user, list)
             SELECT ?, id, ?, ?, ?, ?, ? FROM series WHERE host = ? AND label = ?",
            params![id.0, name, time.0, host, user, list, host, label],
        )?;
        Ok(())
    }

    /// Gives an indexed archive its new id and name after `borg rename`. False when there is no such archive.
    pub fn renamed(
        &mut self,
        gone: &[ArchiveId],
        id: ArchiveId,
        name: &str,
        time: Time,
        list: &[u8],
    ) -> Result<bool> {
        for old in gone {
            let hits = self.db.execute(
                "UPDATE archive SET id = ?, name = ? WHERE id = ? AND time = ? AND list = ? AND n IS NOT NULL",
                params![id.0, name, old.0, time.0, list],
            )?;
            if hits > 0 {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// The archives that borg could not read the last time.
    pub fn failed(&self) -> Result<std::collections::HashSet<ArchiveId>> {
        let mut q = self
            .db
            .prepare("SELECT id FROM archive WHERE failed AND n IS NULL")?;
        let rows = q.query_map([], |r| Ok(ArchiveId(r.get(0)?)))?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    pub fn set_failed(&mut self, id: ArchiveId) -> Result<()> {
        self.db
            .execute("UPDATE archive SET failed = 1 WHERE id = ?", [id.0])?;
        Ok(())
    }

    /// Takes archives out that are not in the repository any more.
    pub fn remove(&mut self, ids: &[ArchiveId]) -> Result<()> {
        let t = self.db.transaction()?;
        let mut by_series: HashMap<i64, Vec<i64>> = HashMap::new();
        for id in ids {
            let found: Option<(i64, Option<i64>)> = t
                .query_row("SELECT series, n FROM archive WHERE id = ?", [id.0], |r| {
                    Ok((r.get(0)?, r.get(1)?))
                })
                .optional()?;
            t.execute("DELETE FROM archive WHERE id = ?", [id.0])?;
            if let Some((series, Some(n))) = found {
                by_series.entry(series).or_default().push(n);
            }
        }
        for (series, gone) in by_series {
            prune(&t, series, &gone)?;
        }
        t.execute(
            "DELETE FROM series WHERE id NOT IN (SELECT series FROM archive)",
            [],
        )?;
        t.commit()?;
        Ok(())
    }

    /// Forgets what is indexed of a series, so that it is read again.
    pub fn restart(&mut self, series: SeriesId) -> Result<()> {
        let t = self.db.transaction()?;
        for table in ["version", "edge", "change", "total"] {
            t.execute(&format!("DELETE FROM {table} WHERE series = ?"), [series.0])?;
        }
        t.execute("UPDATE archive SET n = NULL WHERE series = ?", [series.0])?;
        t.execute("DELETE FROM edge_n WHERE series = ?", [series.0])?;
        t.commit()?;
        Ok(())
    }

    /// Gives back the space of the write-ahead log, which has grown by as much as the last archive wrote. It stays for the
    /// next time when somebody reads in the index just now.
    pub fn tidy(&self) {
        let _ = self
            .db
            .query_row("PRAGMA wal_checkpoint(TRUNCATE)", [], |_| Ok(()));
    }

    /// Starts adding an archive at the end of its series where its time belongs. `Ok(None)` when it lies between
    /// archives that are indexed already.
    pub fn begin(&mut self, archive: ArchiveId) -> Result<Option<Adding<'_>>> {
        Adding::begin(self.db.transaction()?, archive)
    }
}

/// The common part of the names of a series: without the date or number at the end.
pub(crate) fn label(name: &str) -> String {
    let b = name.as_bytes();
    let separator = |c: u8| b"-_. :@+".contains(&c);
    let dateish = |c: u8| c.is_ascii_digit() || separator(c) || c == b'T' || c == b'Z';
    let start = (0..b.len()).find(|&i| {
        b[i].is_ascii_digit()
            && (i == 0 || separator(b[i - 1]))
            && b[i..].iter().all(|c| dateish(*c))
    });
    // The date begins at an ASCII digit, so this is between two characters.
    name[..start.unwrap_or(b.len())]
        .trim_end_matches(|c: char| c.is_ascii() && separator(c as u8))
        .to_string()
}

/// Archives that `borg create` keeps while it runs, or left behind when it was cut off.
pub(crate) fn is_checkpoint(name: &str) -> bool {
    name.rsplit_once(".checkpoint").is_some_and(|(_, end)| {
        end.is_empty()
            || end
                .strip_prefix('.')
                .is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
    })
}

/// A digest of the pieces of an archive's file list: the same for the same files, whatever the archive is called.
pub(crate) fn list_digest(items: &[ChunkId]) -> Vec<u8> {
    let mut hash = Sha256::new();
    items.iter().for_each(|i| hash.update(i));
    hash.finalize()[..16].to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_series_is_the_name_without_its_date() {
        for (name, want) in [
            ("tern-home-2027-03-10T14:00:00", "tern-home"),
            ("tern-home-2027-03-10-140000", "tern-home"),
            ("T480-2027-03-10", "T480"),
            ("T480", "T480"),
            ("arch-001", "arch"),
            ("2027-03-10", ""),
            ("notes", "notes"),
            ("büro-2027-03-10 14:00", "büro"),
        ] {
            assert_eq!(label(name), want, "{name}");
        }
    }

    #[test]
    fn checkpoints() {
        assert!(is_checkpoint("a-2027.checkpoint") && is_checkpoint("a-2027.checkpoint.3"));
        assert!(
            !is_checkpoint("a.checkpoints")
                && !is_checkpoint("checkpoint")
                && !is_checkpoint("a.checkpoint-old")
        );
    }
}
