//! What differs between archives that follow each other, counted for every folder, and taking archives out.

use std::collections::{BTreeMap, HashMap, HashSet};

use rusqlite::types::ValueRef;
use rusqlite::{OptionalExtension, Transaction, params};

use crate::Result;
use crate::adding;
use crate::store::{OPEN_LAST, ROOT, is_folder};

/// How a path was on one side of a change.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Side {
    pub folder: bool,
    pub attr: i64,
    pub size: i64,
    pub mtime: i64,
    /// Tells contents apart.
    pub data: u64,
}

/// Paths that differ between two neighbors: how they were in the older one and are in the newer one. In the order of their
/// ids, which is about the order they have in the file: with many of them, any other order reads its pages again and again.
pub(crate) type Differences = BTreeMap<i64, [Option<Side>; 2]>;

/// Reads `path, mode, attr, size, mtime, data` as a path and one side of a change.
pub(crate) fn side(r: &rusqlite::Row) -> rusqlite::Result<(i64, Side)> {
    let data = match r.get_ref(5)? {
        ValueRef::Blob(b) => Some(b),
        _ => None,
    };
    let side = Side {
        folder: is_folder(r.get(1)?),
        attr: r.get(2)?,
        size: r.get(3)?,
        mtime: r.get(4)?,
        data: tag(data),
    };
    Ok((r.get(0)?, side))
}

pub(crate) fn tag(data: Option<&[u8]>) -> u64 {
    let end = |b: &[u8]| b.iter().take(8).fold(0u64, |n, b| n << 8 | u64::from(*b));
    data.map_or(0, |d| {
        end(d) ^ end(&d[d.len().saturating_sub(8)..]).rotate_left(17) ^ d.len() as u64
    })
}

/// Finds the folders above a folder.
pub(crate) struct Above<'t> {
    parent: rusqlite::Statement<'t>,
    known: HashMap<i64, i64>,
}

impl<'t> Above<'t> {
    pub fn new(t: &'t Transaction) -> Result<Above<'t>> {
        Ok(Above {
            parent: t.prepare("SELECT parent FROM path WHERE id = ?")?,
            known: HashMap::new(),
        })
    }

    fn of(&mut self, id: i64) -> Result<i64> {
        if let Some(p) = self.known.get(&id) {
            return Ok(*p);
        }
        Ok(self.parent.query_row([id], |r| r.get(0))?)
    }

    /// Calls `f` for a folder and all above it, up to the top.
    pub fn each(&mut self, folder: i64, mut f: impl FnMut(i64)) -> Result<()> {
        let mut at = folder;
        f(at);
        while at != ROOT {
            let parent = self.of(at)?;
            self.known.insert(at, parent);
            at = parent;
            f(at);
        }
        Ok(())
    }
}

/// Counts for one folder: added, changed, deleted, folders, bytes, files.
type Counts = [i64; 6];

/// Adds up what changed between two neighbors, for every folder above a change.
pub(crate) struct Tally<'t> {
    above: Above<'t>,
    counts: HashMap<i64, Counts>,
}

impl<'t> Tally<'t> {
    pub fn new(t: &'t Transaction) -> Result<Tally<'t>> {
        Ok(Tally {
            above: Above::new(t)?,
            counts: HashMap::new(),
        })
    }

    /// Counts a path in the folder `folder`: how it was in the older archive and is in the newer one.
    pub fn count(&mut self, folder: i64, old: Option<Side>, new: Option<Side>) -> Result<()> {
        if old == new {
            return Ok(());
        }
        let size = |s: Option<Side>| s.map_or(0, |s| s.size);
        let file = |s: Option<Side>| i64::from(s.is_some_and(|s| !s.folder));
        let (bytes, files) = (size(new) - size(old), file(new) - file(old));
        let one: Counts = match (old, new) {
            // Files that come and go change the time of their folder; that is no change of its own.
            (Some(o), Some(n)) if o.folder && n.folder => match o.attr == n.attr {
                true => return Ok(()),
                false => [0, 0, 0, 1, 0, 0],
            },
            (Some(o), Some(n)) if o.folder || n.folder => {
                [file(new), 0, file(old), 1, bytes, files]
            }
            (Some(_), Some(_)) => [0, 1, 0, 0, bytes, files],
            (None, Some(n)) if n.folder => [0, 0, 0, 1, 0, 0],
            (Some(o), None) if o.folder => [0, 0, 0, 1, 0, 0],
            (None, _) => [1, 0, 0, 0, bytes, files],
            (_, None) => [0, 0, 1, 0, bytes, files],
        };
        let counts = &mut self.counts;
        self.above.each(folder, |f| {
            let sum = counts.entry(f).or_default();
            sum.iter_mut().zip(one).for_each(|(s, o)| *s += o);
        })
    }

    /// Writes the counts as those of archive `n`. Returns the bytes and files each folder gained.
    pub fn save(self, t: &Transaction, series: i64, n: i64) -> Result<Vec<(i64, (i64, i64))>> {
        t.execute("DELETE FROM change WHERE series = ? AND n = ?", [series, n])?;
        let mut insert = t.prepare("INSERT INTO change VALUES(?, ?, ?, ?, ?, ?, ?, ?, ?)")?;
        let mut counts: Vec<(i64, Counts)> = self.counts.into_iter().collect();
        counts.sort_unstable();
        for (folder, c) in &counts {
            insert.execute([series, *folder, n, c[0], c[1], c[2], c[3], c[4], c[5]])?;
        }
        Ok(counts.into_iter().map(|(f, c)| (f, (c[4], c[5]))).collect())
    }
}

/// Writes what changed in archive `n` for every folder above a change. Returns the bytes and files each gained.
pub(crate) fn save_changes(
    t: &Transaction,
    series: i64,
    n: i64,
    all: Differences,
) -> Result<Vec<(i64, (i64, i64))>> {
    let mut tally = Tally::new(t)?;
    for (path, [old, new]) in all {
        let folder = tally.above.of(path)?;
        tally.count(folder, old, new)?;
    }
    tally.save(t, series, n)
}

pub(crate) fn add_totals(
    t: &Transaction,
    series: i64,
    sums: impl Iterator<Item = (i64, (i64, i64))>,
) -> Result<()> {
    let mut add = t.prepare(
        "INSERT INTO total VALUES(?1, ?2, ?3, ?4)
         ON CONFLICT DO UPDATE SET bytes = bytes + ?3, files = files + ?4",
    )?;
    for (folder, (bytes, files)) in sums {
        add.execute([series, folder, bytes, files])?;
    }
    Ok(())
}

/// What differs between neighbors `(older, newer)`, by the number of the newer one, from the versions that end or begin
/// there. Looks at every version once.
pub(crate) fn between(
    t: &Transaction,
    series: i64,
    pairs: &[(i64, i64)],
) -> Result<HashMap<i64, Differences>> {
    let mut out: HashMap<i64, Differences> = HashMap::new();
    let by_older: HashMap<i64, i64> = pairs.iter().copied().collect();
    let newer: HashSet<i64> = pairs.iter().map(|p| p.1).collect();
    t.execute_batch(
        "CREATE TEMP TABLE IF NOT EXISTS ends(n INTEGER PRIMARY KEY); DELETE FROM temp.ends;",
    )?;
    for (a, b) in pairs {
        t.execute("INSERT OR IGNORE INTO temp.ends VALUES(?), (?)", [a, b])?;
    }
    let mut q = t.prepare(
        "SELECT v.path, a.mode, v.attr, v.size, v.mtime, v.data, v.first, v.last FROM version v JOIN attr a ON a.id = v.attr
         WHERE v.series = ? AND (v.first IN (SELECT n FROM temp.ends) OR v.last IN (SELECT n FROM temp.ends))",
    )?;
    let mut rows = q.query([series])?;
    while let Some(r) = rows.next()? {
        let (path, side) = side(r)?;
        let (first, last): (i64, i64) = (r.get(6)?, r.get(7)?);
        if newer.contains(&first) {
            out.entry(first).or_default().entry(path).or_default()[1] = Some(side);
        }
        if let Some(n) = by_older.get(&last) {
            out.entry(*n).or_default().entry(path).or_default()[0] = Some(side);
        }
    }
    Ok(out)
}

/// Takes archives out of a series whose rows in `archive` are gone already.
pub(crate) fn prune(t: &Transaction, series: i64, gone: &[i64]) -> Result<()> {
    let left: Vec<i64> = t
        .prepare("SELECT n FROM archive WHERE series = ? AND n IS NOT NULL ORDER BY n")?
        .query_map([series], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let (Some(&oldest), Some(&newest)) = (left.first(), left.last()) else {
        for table in ["version", "edge", "edge_n", "change", "total"] {
            t.execute(&format!("DELETE FROM {table} WHERE series = ?"), [series])?;
        }
        return Ok(());
    };

    // Folders held this much more or less before the archives that are now gone from the end.
    let undone: Vec<(i64, (i64, i64))> = t
        .prepare("SELECT folder, -sum(bytes), -sum(files) FROM change WHERE series = ? AND n > ? GROUP BY folder")?
        .query_map([series, newest], |r| Ok((r.get(0)?, (r.get(1)?, r.get(2)?))))?
        .collect::<rusqlite::Result<_>>()?;
    add_totals(t, series, undone.into_iter())?;

    t.execute_batch("CREATE TEMP TABLE IF NOT EXISTS gone(n INTEGER PRIMARY KEY, up, down); DELETE FROM temp.gone;")?;
    let mut pairs = Vec::new();
    for &n in gone {
        let i = left.partition_point(|l| *l < n);
        let (down, up) = (i.checked_sub(1).map(|i| left[i]), left.get(i).copied());
        t.execute(
            "INSERT INTO temp.gone VALUES(?, ?, ?)",
            params![n, up, down],
        )?;
        if let (Some(down), Some(up)) = (down, up) {
            pairs.push((down, up));
        }
    }
    pairs.sort_unstable();
    pairs.dedup();
    t.execute(
        "UPDATE version SET first = coalesce((SELECT up FROM temp.gone WHERE n = first), ?)
         WHERE series = ? AND first IN (SELECT n FROM temp.gone)",
        [OPEN_LAST + 1, series],
    )?;
    t.execute(
        "UPDATE version SET last = coalesce((SELECT down FROM temp.gone WHERE n = last), -1)
         WHERE series = ? AND last IN (SELECT n FROM temp.gone)",
        [series],
    )?;
    let (lost, dead): (HashSet<i64>, HashSet<i64>) = t
        .prepare("DELETE FROM version WHERE series = ? AND first > last RETURNING path, id")?
        .query_map([series], |r| Ok((r.get::<_, i64>(0)?, r.get::<_, i64>(1)?)))?
        .collect::<rusqlite::Result<_>>()?;
    adding::forget_versions(t, series, &dead)?;

    t.execute(
        "DELETE FROM change WHERE series = ? AND (n IN (SELECT n FROM temp.gone) OR n = ?)",
        [series, oldest],
    )?;
    let mut all = between(t, series, &pairs)?;
    for (_, newer) in &pairs {
        save_changes(t, series, *newer, all.remove(newer).unwrap_or_default())?;
    }
    forget_paths(t, lost)?;
    t.execute(
        "DELETE FROM piece WHERE id NOT IN (SELECT piece FROM version WHERE piece IS NOT NULL)",
        [],
    )?;
    Ok(())
}

/// Deletes paths that nothing refers to any more, so that names do not outlive their backups.
fn forget_paths(t: &Transaction, paths: HashSet<i64>) -> Result<()> {
    let mut used = t.prepare("SELECT 1 FROM version WHERE path = ?1 UNION ALL SELECT 1 FROM path WHERE parent = ?1 LIMIT 1")?;
    let mut delete = t.prepare("DELETE FROM path WHERE id = ? RETURNING parent")?;
    // Named one by one, the series let `change` and `total` be searched by their keys and not from start to end.
    let series: Vec<i64> = t
        .prepare("SELECT id FROM series")?
        .query_map([], |r| r.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    let mut changes = t.prepare("DELETE FROM change WHERE series = ? AND folder = ?")?;
    let mut totals = t.prepare("DELETE FROM total WHERE series = ? AND folder = ?")?;
    for path in paths {
        let mut at = path;
        while at != ROOT && !used.exists([at])? {
            let Some(parent) = delete.query_row([at], |r| r.get(0)).optional()? else {
                break;
            };
            for series in &series {
                changes.execute([series, &at])?;
                totals.execute([series, &at])?;
            }
            at = parent;
        }
    }
    Ok(())
}
