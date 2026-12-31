//! Adding one archive to the index, and taking archives out: what differs from the neighbor becomes new versions.

use std::collections::{HashMap, HashSet};

use rusqlite::{OptionalExtension, Transaction, params};

use crate::changes::{Above, Side, Tally, add_totals, between, save_changes, side, tag};
use crate::link::ChunkId;
use crate::store::{
    DAMAGED, NEW, NO_PLACE, OLD, OPEN_FIRST, OPEN_LAST, PARTIAL, ROOT, Row, START, Text, is_folder,
};
use crate::{ArchiveId, Result};

/// Where an archive goes, with the number of its neighbor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Place {
    /// The first one of its series.
    Alone,
    /// Older than all that are indexed.
    Before(i64),
    /// Newer than all that are indexed.
    After(i64),
}

/// The entries that start within one piece of the file list.
#[derive(Debug)]
pub(crate) struct Stretch {
    pub chunk: ChunkId,
    /// Where the first of them starts. `None` when `chunk` is no piece, so that nothing can be read there.
    pub start: Option<usize>,
    /// What is before that: the end of an entry that began in an earlier piece.
    pub head: Vec<u8>,
    /// The start of an entry that goes on in the next piece.
    pub rest: Vec<u8>,
    pub versions: Vec<i64>,
}

struct Edge {
    rowid: i64,
    rest: Vec<u8>,
    versions: Vec<i64>,
    used: bool,
}

/// A version as it is in the index.
struct Stored {
    id: i64,
    attr: i64,
    flags: i64,
    size: i64,
    mtime: i64,
    link: Option<i64>,
    piece: Option<i64>,
    data: Option<Vec<u8>>,
    /// Put there by this archive.
    new: bool,
}

/// The first name of a file with several: its path, contents and size.
#[derive(Clone)]
struct First {
    path: i64,
    data: Option<Vec<u8>>,
    size: i64,
}

/// An archive on its way into the index. Nothing is kept unless `finish` is called.
pub(crate) struct Adding<'a> {
    t: Transaction<'a>,
    series: i64,
    archive: ArchiveId,
    n: i64,
    place: Place,
    /// The edge is the file list of the neighbor itself, not of an archive that was removed since.
    exact: bool,
    edge: HashMap<(ChunkId, usize), Edge>,
    heads: HashMap<ChunkId, Vec<u8>>,
    /// Versions of the entries that lie across two pieces: at the edge, and in this archive.
    across_before: Vec<i64>,
    across: Vec<i64>,
    fresh: Vec<Stretch>,
    /// Versions at the edge whose path has another version in this archive.
    replaced: HashSet<i64>,
    /// New versions by path, each with the folder it is in. Not filled for the first archive of a series.
    came: HashMap<i64, (i64, Side)>,
    /// Bytes and files directly in each folder, for the first archive of a series.
    held: HashMap<i64, (i64, i64)>,
    attrs: HashMap<Vec<u8>, i64>,
    /// The folders above the last entry, each with its id.
    trail: Vec<(Vec<u8>, i64)>,
    /// Files with several names, by the name that has the contents.
    firsts: HashMap<Vec<u8>, First>,
}

impl<'a> Adding<'a> {
    pub fn begin(t: Transaction<'a>, archive: ArchiveId) -> Result<Option<Adding<'a>>> {
        let (series, time, name): (i64, i64, String) = t.query_row(
            "SELECT series, time, name FROM archive WHERE id = ?",
            [archive.0],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )?;
        let end = |order: &str| {
            t.query_row(
                &format!(
                    "SELECT n, time, name FROM archive WHERE series = ? AND n IS NOT NULL ORDER BY n {order} LIMIT 1"
                ),
                [series],
                |r| Ok((r.get::<_, i64>(0)?, (r.get::<_, i64>(1)?, r.get::<_, String>(2)?))),
            )
            .optional()
        };
        let at = (time, name);
        let place = match (end("ASC")?, end("DESC")?) {
            (Some((n, old)), _) if at < old => Place::Before(n),
            (_, Some((n, new))) if at > new => Place::After(n),
            (None, _) | (_, None) => Place::Alone,
            _ => return Ok(None),
        };
        // Archives that were removed at the end keep their number, because versions may still carry it.
        let edge_n = |side: i64| {
            t.query_row(
                "SELECT n FROM edge_n WHERE series = ? AND side = ?",
                [series, side],
                |r| r.get::<_, i64>(0),
            )
        };
        let (n, exact) = match place {
            Place::Alone => (START, true),
            Place::Before(oldest) => (edge_n(OLD)?.min(oldest) - 1, edge_n(OLD)? == oldest),
            Place::After(newest) => (edge_n(NEW)?.max(newest) + 1, edge_n(NEW)? == newest),
        };
        let mut adding = Adding {
            t,
            series,
            archive,
            n,
            place,
            exact,
            edge: HashMap::new(),
            heads: HashMap::new(),
            across_before: Vec::new(),
            across: Vec::new(),
            fresh: Vec::new(),
            replaced: HashSet::new(),
            came: HashMap::new(),
            held: HashMap::new(),
            attrs: HashMap::new(),
            trail: Vec::new(),
            firsts: HashMap::new(),
        };
        adding.load_edge()?;
        Ok(Some(adding))
    }

    fn side(&self) -> Option<i64> {
        match self.place {
            Place::Alone => None,
            Place::Before(_) => Some(OLD),
            Place::After(_) => Some(NEW),
        }
    }

    fn load_edge(&mut self) -> Result<()> {
        let Some(side) = self.side() else {
            return Ok(());
        };
        let mut q = self
            .t
            .prepare("SELECT rowid, chunk, start, head, rest, versions FROM edge WHERE series = ? AND side = ?")?;
        let mut rows = q.query([self.series, side])?;
        while let Some(r) = rows.next()? {
            let versions = unpack(r.get_ref(5)?.as_blob().unwrap_or_default());
            let Some(chunk) = r.get::<_, Option<ChunkId>>(1)? else {
                self.across_before = versions;
                continue;
            };
            let edge = Edge {
                rowid: r.get(0)?,
                rest: r.get(4)?,
                versions,
                used: false,
            };
            let start: i64 = r.get(2)?;
            if start >= 0 {
                self.heads.insert(chunk, r.get(3)?);
            }
            // Below zero it is a place that no stretch has, so it is not reused.
            self.edge.insert((chunk, start as usize), edge);
        }
        Ok(())
    }

    /// The end of an entry that began before a piece of the file list, when the neighbor has that piece.
    pub fn head(&self, chunk: &ChunkId) -> Option<&[u8]> {
        self.heads.get(chunk).map(Vec::as_slice)
    }

    /// Takes the entries of a stretch over from the neighbor as they are. Returns the bytes left at its end; `None` when
    /// the neighbor has no such stretch.
    pub fn reuse(&mut self, chunk: &ChunkId, start: usize) -> Option<Vec<u8>> {
        let edge = self.edge.get_mut(&(*chunk, start))?;
        edge.used = true;
        Some(edge.rest.clone())
    }

    /// Where borg's own entries are: in one piece of the file list from `start` on, or across several, where `start` is
    /// counted back from the end of the first.
    pub fn piece(&mut self, chunks: &[ChunkId], start: usize) -> Result<i64> {
        let chunks = chunks.concat();
        self.t
            .prepare_cached("INSERT OR IGNORE INTO piece(chunks, start) VALUES(?, ?)")?
            .execute(params![chunks, start as i64])?;
        Ok(self
            .t
            .prepare_cached("SELECT id FROM piece WHERE chunks = ? AND start = ?")?
            .query_row(params![chunks, start as i64], |r| r.get(0))?)
    }

    /// Keeps a stretch whose entries went through `row`.
    pub fn keep(&mut self, stretch: Stretch) {
        self.fresh.push(stretch);
    }

    /// Keeps an entry that lies across two pieces, or that has no place in a piece at all.
    pub fn keep_across(&mut self, version: i64) {
        self.across.push(version);
    }

    /// Adds one entry of the archive and returns its version. `None` for the top folder and for paths that lead out of
    /// the archive. `across`: the entry lies across two pieces, so no stretch will tell where it is.
    pub fn row(&mut self, row: &Row, piece: Option<i64>, across: bool) -> Result<Option<i64>> {
        let Some((path, new_path)) = self.path(row)? else {
            return Ok(None);
        };
        let attr = self.attr(row)?;
        let mut flags = if row.whole { 0 } else { PARTIAL };
        flags |= if row.damaged { DAMAGED } else { 0 };
        let mut size = i64::try_from(row.size).unwrap_or(i64::MAX);
        let mut data = row.data.map(<[u8]>::to_vec);
        let mut link = None;
        // Only a regular file has contents; `borg list` gives a symlink the length of its target.
        if row.mode & libc::S_IFMT != libc::S_IFREG {
            size = 0;
        } else if let Some(first) = row.first_name {
            match self.first(first)? {
                Some(f) => (link, data, size) = (Some(f.path), f.data, f.size),
                None => flags |= PARTIAL,
            }
        } else if row.hard_link {
            link = Some(path);
            let first = First {
                path,
                data: data.clone(),
                size,
            };
            self.firsts.insert(row.path.to_vec(), first);
        }
        let new = Stored {
            id: 0,
            attr,
            flags,
            size,
            mtime: row.mtime,
            link,
            piece,
            data,
            new: true,
        };
        let stored = if new_path {
            Vec::new()
        } else {
            self.stored(path)?
        };
        let mine = stored.iter().find(|s| s.new);
        let mut same = None;
        for s in &stored {
            if self.same(s, &new)? {
                same = Some(s);
            }
        }
        if let Some(same) = same {
            if let (false, Some(mine)) = (same.new, mine) {
                // The path is in the archive twice. The later entry counts, as in `borg extract`.
                self.t
                    .prepare_cached("DELETE FROM version WHERE id = ?")?
                    .execute([mine.id])?;
                self.came.remove(&path);
                self.replaced.remove(&same.id);
            }
            if row.whole && same.flags & PARTIAL != 0 && flags & PARTIAL == 0 {
                self.write(same.id, &new, piece)?;
            } else if across && matches!(self.place, Place::After(_)) && piece != same.piece {
                // The newer place lives longer: older archives are removed first. For entries within one piece the edge
                // tells the newest place, and `finish` notes it when the version ends.
                self.t
                    .prepare_cached("UPDATE version SET piece = ? WHERE id = ?")?
                    .execute(params![piece, same.id])?;
            }
            return Ok(Some(same.id));
        }
        if let Some(mine) = mine {
            self.write(mine.id, &new, piece)?;
            self.note(path, row.mode, &new, Some(mine))?;
            return Ok(Some(mine.id));
        }
        self.replaced.extend(stored.iter().map(|s| s.id));
        let (first, last) = match self.place {
            Place::Alone => (OPEN_FIRST, OPEN_LAST),
            Place::Before(_) => (OPEN_FIRST, self.n),
            Place::After(_) => (self.n, OPEN_LAST),
        };
        self.t
            .prepare_cached(
                "INSERT INTO version(series, path, attr, flags, size, mtime, first, last, piece, link, data)
                 VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?, ?, ?)",
            )?
            .execute(params![
                self.series, path, attr, flags, size, row.mtime, first, last, piece, link, new.data
            ])?;
        let id = self.t.last_insert_rowid();
        self.note(path, row.mode, &new, None)?;
        Ok(Some(id))
    }

    fn write(&self, id: i64, v: &Stored, piece: Option<i64>) -> Result<()> {
        self.t
            .prepare_cached("UPDATE version SET attr = ?, flags = ?, size = ?, mtime = ?, piece = ?, link = ?, data = ? WHERE id = ?")?
            .execute(params![v.attr, v.flags, v.size, v.mtime, piece, v.link, v.data, id])?;
        Ok(())
    }

    /// Remembers what a new version adds, in place of `instead`.
    fn note(&mut self, path: i64, mode: u32, new: &Stored, instead: Option<&Stored>) -> Result<()> {
        let side = Side {
            folder: is_folder(mode),
            attr: new.attr,
            size: new.size,
            mtime: new.mtime,
            data: tag(new.data.as_deref()),
        };
        let parent = self.trail[..self.trail.len() - usize::from(side.folder)]
            .last()
            .map_or(ROOT, |t| t.1);
        if self.place != Place::Alone {
            self.came.insert(path, (parent, side));
            return Ok(());
        }
        let held = self.held.entry(parent).or_default();
        if let Some(old) = instead {
            let folder: bool = self
                .t
                .prepare_cached("SELECT mode FROM attr WHERE id = ?")?
                .query_row([old.attr], |r| Ok(is_folder(r.get(0)?)))?;
            held.0 -= old.size;
            held.1 -= i64::from(!folder);
        }
        held.0 += side.size;
        held.1 += i64::from(!side.folder);
        Ok(())
    }

    /// The id of the entry's path, and whether the path is new. Folders above it are added as needed.
    fn path(&mut self, row: &Row) -> Result<Option<(i64, bool)>> {
        let mut parts: Vec<&[u8]> = row
            .path
            .split(|b| *b == b'/')
            .filter(|p| !p.is_empty() && *p != b".")
            .collect();
        if parts.contains(&&b".."[..]) {
            return Ok(None);
        }
        let Some(name) = parts.pop() else {
            return Ok(None);
        };
        let shared = self
            .trail
            .iter()
            .zip(&parts)
            .take_while(|(t, p)| t.0 == **p)
            .count();
        self.trail.truncate(shared);
        for part in &parts[shared..] {
            let parent = self.trail.last().map_or(ROOT, |t| t.1);
            let (id, _) = self.child(parent, part)?;
            self.trail.push((part.to_vec(), id));
        }
        let parent = self.trail.last().map_or(ROOT, |t| t.1);
        let found = self.child(parent, name)?;
        if is_folder(row.mode) {
            self.trail.push((name.to_vec(), found.0));
        }
        Ok(Some(found))
    }

    fn child(&mut self, parent: i64, name: &[u8]) -> Result<(i64, bool)> {
        // In the first archive most paths are new; later, most are known.
        if self.place != Place::Alone
            && let Some(id) = self.find(parent, name)?
        {
            return Ok((id, false));
        }
        let added = self
            .t
            .prepare_cached("INSERT OR IGNORE INTO path(parent, name) VALUES(?, ?)")?
            .execute(params![parent, Text(name)])?;
        if added > 0 {
            return Ok((self.t.last_insert_rowid(), true));
        }
        let id = self.find(parent, name)?;
        Ok((id.ok_or(rusqlite::Error::QueryReturnedNoRows)?, false))
    }

    fn find(&self, parent: i64, name: &[u8]) -> Result<Option<i64>> {
        Ok(self
            .t
            .prepare_cached("SELECT id FROM path WHERE parent = ? AND name = ?")?
            .query_row(params![parent, Text(name)], |r| r.get(0))
            .optional()?)
    }

    /// The versions of a path at the edge, and the one this archive put there.
    fn stored(&self, path: i64) -> Result<Vec<Stored>> {
        let (first, last) = match self.place {
            Place::Alone | Place::Before(_) => (OPEN_FIRST, None),
            Place::After(_) => (OPEN_LAST, Some(OPEN_LAST)),
        };
        let mut q = self.t.prepare_cached(
            "SELECT id, attr, flags, size, mtime, data, first, last, link, piece FROM version INDEXED BY version_path
             WHERE path = ? AND series = ? AND (first = ? OR last = ?)",
        )?;
        let rows = q.query_map(params![path, self.series, first, last], |r| {
            let (first, last): (i64, i64) = (r.get(6)?, r.get(7)?);
            Ok(Stored {
                id: r.get(0)?,
                attr: r.get(1)?,
                flags: r.get(2)?,
                size: r.get(3)?,
                mtime: r.get(4)?,
                data: r.get(5)?,
                link: r.get(8)?,
                piece: r.get(9)?,
                new: match self.place {
                    Place::Alone => true,
                    Place::Before(_) => last == self.n,
                    Place::After(_) => first == self.n,
                },
            })
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    }

    fn same(&self, a: &Stored, b: &Stored) -> Result<bool> {
        if a.size != b.size || (a.flags ^ b.flags) & DAMAGED != 0 {
            return Ok(false);
        }
        if (a.flags | b.flags) & PARTIAL == 0 {
            return Ok(a.attr == b.attr
                && a.mtime == b.mtime
                && a.link == b.link
                && a.data == b.data);
        }
        // `borg list` rounds times to microseconds, by way of a floating-point number, and leaves some fields out.
        if a.mtime.abs_diff(b.mtime) > 2000 {
            return Ok(false);
        }
        if a.attr == b.attr {
            return Ok(true);
        }
        Ok(self
            .t
            .prepare_cached(
                "SELECT 1 FROM attr a JOIN attr b USING(mode, uid, gid, user, grp) WHERE a.id = ? AND b.id = ?",
            )?
            .exists([a.attr, b.attr])?)
    }

    /// A file with several names, by the name borg stored the contents with. Borg puts that one first.
    fn first(&mut self, name: &[u8]) -> Result<Option<First>> {
        if let Some(found) = self.firsts.get(name) {
            return Ok(Some(found.clone()));
        }
        let mut id = ROOT;
        for part in name
            .split(|b| *b == b'/')
            .filter(|p| !p.is_empty() && *p != b".")
        {
            match self.find(id, part)? {
                Some(next) => id = next,
                None => return Ok(None),
            }
        }
        let mut stored = self.stored(id)?;
        stored.sort_by_key(|s| s.new);
        let found = stored.pop().map(|s| First {
            path: id,
            data: s.data,
            size: s.size,
        });
        if let Some(found) = &found {
            self.firsts.insert(name.to_vec(), found.clone());
        }
        Ok(found)
    }

    fn attr(&mut self, row: &Row) -> Result<i64> {
        let mut key = Vec::with_capacity(64);
        for n in [
            row.mode,
            row.uid,
            row.gid,
            row.user.len() as u32,
            row.group.len() as u32,
        ] {
            key.extend(n.to_le_bytes());
        }
        key.extend([row.user, row.group, row.extra].concat());
        if let Some(id) = self.attrs.get(&key) {
            return Ok(*id);
        }
        let values = params![
            row.mode,
            row.uid,
            row.gid,
            Text(row.user),
            Text(row.group),
            row.extra
        ];
        self.t
            .prepare_cached("INSERT OR IGNORE INTO attr(mode, uid, gid, user, grp, extra) VALUES(?, ?, ?, ?, ?, ?)")?
            .execute(values)?;
        let id = self
            .t
            .prepare_cached(
                "SELECT id FROM attr WHERE mode = ? AND uid = ? AND gid = ? AND user = ? AND grp = ? AND extra = ?",
            )?
            .query_row(values, |r| r.get(0))?;
        // Files with attributes of their own could be many.
        if self.attrs.len() > 20_000 {
            self.attrs.clear();
        }
        self.attrs.insert(key, id);
        Ok(id)
    }

    /// The archive is complete: closes the versions that are not in it and saves everything.
    pub fn finish(mut self, list: Option<&[u8]>) -> Result<()> {
        let mut gone: HashSet<i64> = HashSet::new();
        for e in self.edge.values().filter(|e| !e.used) {
            gone.extend(&e.versions);
        }
        gone.extend(&self.across_before);
        let here = self
            .edge
            .values()
            .filter(|e| e.used)
            .flat_map(|e| &e.versions);
        for v in here
            .chain(self.fresh.iter().flat_map(|s| &s.versions))
            .chain(&self.across)
        {
            gone.remove(v);
        }
        gone.extend(&self.replaced);
        // In the order of the file. Any other order writes and reads its pages again and again when there are many.
        let mut gone: Vec<i64> = gone.into_iter().collect();
        gone.sort_unstable();

        match self.place {
            Place::Alone => self.first_totals()?,
            Place::Before(neighbor) | Place::After(neighbor) => {
                let older = matches!(self.place, Place::Before(_));
                let came = std::mem::take(&mut self.came);
                let places = if older {
                    HashMap::new()
                } else {
                    self.last_places(&gone)?
                };
                let mut close = self.t.prepare(if older {
                    "UPDATE version SET first = ?, piece = coalesce(?, piece) WHERE id = ?"
                } else {
                    "UPDATE version SET last = ?, piece = coalesce(?, piece) WHERE id = ?"
                })?;
                for v in &gone {
                    close.execute(params![neighbor, places.get(v), v])?;
                }
                drop(close);
                let (from, to) = if older {
                    (self.n, neighbor)
                } else {
                    (neighbor, self.n)
                };
                let totals = if self.exact {
                    self.changes(came, &gone, older)?
                        .save(&self.t, self.series, to)?
                } else {
                    let differences = between(&self.t, self.series, &[(from, to)])?
                        .remove(&to)
                        .unwrap_or_default();
                    save_changes(&self.t, self.series, to, differences)?
                };
                if !older {
                    add_totals(&self.t, self.series, totals.into_iter())?;
                }
            }
        }
        self.save_edge()?;
        self.t.execute(
            "UPDATE archive SET n = ?, failed = 0, list = coalesce(?, list) WHERE id = ?",
            params![self.n, list, self.archive.0],
        )?;
        self.t.commit()?;
        Ok(())
    }

    /// The pieces that versions were in at the edge. They were noted for the archive that brought each version, which is
    /// likely to be removed before the last one that has it.
    fn last_places(&mut self, gone: &[i64]) -> Result<HashMap<i64, i64>> {
        let edge = std::mem::take(&mut self.edge);
        let mut places = HashMap::new();
        for ((chunk, start), e) in edge.iter().filter(|(_, e)| !e.used) {
            let mut ended = e
                .versions
                .iter()
                .filter(|v| gone.binary_search(v).is_ok())
                .peekable();
            // Below zero is no place, see `NO_PLACE`.
            if ended.peek().is_some() && *start as i64 >= 0 {
                let piece = self.piece(&[*chunk], *start)?;
                places.extend(ended.map(|v| (*v, piece)));
            }
        }
        self.edge = edge;
        Ok(places)
    }

    /// What differs from the neighbor. `came` are the new versions of this archive, `gone` those that only the neighbor
    /// has, at most one for each path. `older`: this archive is the older one.
    fn changes(
        &self,
        mut came: HashMap<i64, (i64, Side)>,
        gone: &[i64],
        older: bool,
    ) -> Result<Tally<'_>> {
        let mut tally = Tally::new(&self.t)?;
        let mut count = |folder, neighbor, here| match older {
            true => tally.count(folder, here, neighbor),
            false => tally.count(folder, neighbor, here),
        };
        let mut q = self.t.prepare(
            "SELECT v.path, a.mode, v.attr, v.size, v.mtime, v.data, p.parent
             FROM version v JOIN attr a ON a.id = v.attr JOIN path p ON p.id = v.path WHERE v.id = ?",
        )?;
        for v in gone {
            // A version of an archive that was removed since is not there any more.
            let found = q
                .query_row([v], |r| Ok((side(r)?, r.get::<_, i64>(6)?)))
                .optional()?;
            if let Some(((path, was), folder)) = found {
                count(folder, Some(was), came.remove(&path).map(|c| c.1))?;
            }
        }
        for (folder, is) in came.into_values() {
            count(folder, None, Some(is))?;
        }
        Ok(tally)
    }

    fn first_totals(&mut self) -> Result<()> {
        let held = std::mem::take(&mut self.held);
        let mut sums: HashMap<i64, (i64, i64)> = HashMap::new();
        let mut above = Above::new(&self.t)?;
        let mut held: Vec<(i64, (i64, i64))> = held.into_iter().collect();
        held.sort_unstable();
        for (folder, (bytes, files)) in held {
            above.each(folder, |f| {
                let sum = sums.entry(f).or_default();
                sum.0 += bytes;
                sum.1 += files;
            })?;
        }
        drop(above);
        add_totals(&self.t, self.series, sums.into_iter())
    }

    fn save_edge(&self) -> Result<()> {
        let sides: &[i64] = match self.place {
            Place::Alone => &[OLD, NEW],
            Place::Before(_) => &[OLD],
            Place::After(_) => &[NEW],
        };
        let mut delete = self.t.prepare("DELETE FROM edge WHERE rowid = ?")?;
        for e in self.edge.values().filter(|e| !e.used) {
            delete.execute([e.rowid])?;
        }
        let mut insert = self
            .t
            .prepare("INSERT INTO edge VALUES(?, ?, ?, ?, ?, ?, ?)")?;
        for side in sides {
            self.t.execute(
                "DELETE FROM edge WHERE series = ? AND side = ? AND chunk IS NULL",
                [self.series, *side],
            )?;
            insert.execute(params![
                self.series,
                side,
                None::<Vec<u8>>,
                0,
                b"",
                b"",
                pack(&self.across)
            ])?;
            for s in &self.fresh {
                insert.execute(params![
                    self.series,
                    side,
                    s.chunk,
                    s.start.map_or(NO_PLACE, |start| start as i64),
                    s.head,
                    s.rest,
                    pack(&s.versions)
                ])?;
            }
            self.t.execute(
                "INSERT OR REPLACE INTO edge_n VALUES(?, ?, ?)",
                [self.series, *side, self.n],
            )?;
        }
        Ok(())
    }
}

/// Takes versions that were deleted out of the stretches at the edges. A stretch that had one is not whole any more, so
/// it is read again when the next archive has it; until then it still says which versions that archive may end.
pub(crate) fn forget_versions(t: &Transaction, series: i64, dead: &HashSet<i64>) -> Result<()> {
    if dead.is_empty() {
        return Ok(());
    }
    let mut change =
        t.prepare("UPDATE edge SET versions = ?, start = -1 - rowid WHERE rowid = ?")?;
    let mut all = t.prepare("SELECT rowid, versions FROM edge WHERE series = ?")?;
    let stretches: Vec<(i64, Vec<i64>)> = all
        .query_map([series], |r| {
            let versions = unpack(r.get_ref(1)?.as_blob().unwrap_or_default());
            Ok((r.get(0)?, versions))
        })?
        .collect::<rusqlite::Result<_>>()?;
    for (rowid, mut versions) in stretches {
        let before = versions.len();
        versions.retain(|v| !dead.contains(v));
        if versions.len() < before {
            change.execute(params![pack(&versions), rowid])?;
        }
    }
    Ok(())
}

/// Version ids as differences from one to the next, in as few bytes as each needs. Most follow each other.
fn pack(ids: &[i64]) -> Vec<u8> {
    let mut out = Vec::with_capacity(ids.len() + 8);
    let mut last = 0i64;
    for id in ids {
        let step = id - last;
        let mut n = (step << 1 ^ step >> 63) as u64;
        while n >= 0x80 {
            out.push(n as u8 | 0x80);
            n >>= 7;
        }
        out.push(n as u8);
        last = *id;
    }
    out
}

pub(crate) fn unpack(bytes: &[u8]) -> Vec<i64> {
    let mut out = Vec::with_capacity(bytes.len());
    let (mut last, mut n, mut shift) = (0i64, 0u64, 0);
    for b in bytes {
        n |= u64::from(b & 0x7f) << shift;
        shift += 7;
        if b & 0x80 == 0 {
            last += (n >> 1) as i64 ^ -((n & 1) as i64);
            out.push(last);
            (n, shift) = (0, 0);
        }
    }
    out
}
