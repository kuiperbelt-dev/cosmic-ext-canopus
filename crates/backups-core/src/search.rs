//! Finding files by name.

use std::collections::HashMap;

use rusqlite::OptionalExtension;

use crate::index::{At, Index};
use crate::store::ROOT;
use crate::{Found, Result, Search, SearchResults};

impl Index {
    /// Looks through the names of all files that were ever in the series.
    pub fn search(&self, search: &Search) -> Result<SearchResults> {
        let _same = self.db.unchecked_transaction()?;
        let words: Vec<Word> = search.text.split_whitespace().map(Word::new).collect();
        let line = self.line(search.series)?;
        let (Some(folder), Some(newest)) = (self.path_id(&search.folder)?, line.archives.last())
        else {
            return Ok(SearchResults::default());
        };
        if words.is_empty() || search.limit == 0 {
            return Ok(SearchResults::default());
        }
        let mut newest_version = self.db.prepare_cached(
            "SELECT max(last) FROM version INDEXED BY version_path WHERE path = ? AND series = ? HAVING count(*) > 0",
        )?;
        let mut inside: HashMap<i64, bool> =
            HashMap::from([(folder, true), (ROOT, folder == ROOT)]);
        let (mut there, mut deleted) = (Vec::new(), Vec::new());
        let mut more = false;
        let mut q = self
            .db
            .prepare_cached("SELECT id, parent, name FROM path")?;
        let mut rows = q.query([])?;
        while let Some(r) = rows.next()? {
            let name = r.get_ref(2)?.as_bytes().unwrap_or_default();
            if !words.iter().all(|w| w.is_in(name)) {
                continue;
            }
            let (id, parent): (i64, i64) = (r.get(0)?, r.get(1)?);
            if !self.is_inside(parent, &mut inside)? {
                continue;
            }
            let Some(last) = newest_version
                .query_row([id, search.series.0], |r| r.get::<_, i64>(0))
                .optional()?
            else {
                continue;
            };
            let list = if last >= newest.0 {
                &mut there
            } else {
                &mut deleted
            };
            if list.len() < search.limit {
                list.push((id, last));
            } else {
                more = true;
                if last >= newest.0 {
                    break;
                }
            }
        }
        let mut known = HashMap::new();
        let mut found = Vec::new();
        for (list, deleted) in [(there, false), (deleted, true)] {
            let mut part = Vec::with_capacity(list.len());
            for (id, last) in list {
                let Some(i) = line.up_to(last) else { continue };
                let (n, archive, time) = line.archives[i];
                let at = At {
                    series: search.series.0,
                    n,
                };
                let path = self.path_of(id, &mut known)?;
                let Some(v) = self.version_at(at, id, &path)? else {
                    continue;
                };
                let versions = self.all_versions(search.series, id, &path, &line)?.len() as u32;
                part.push(Found {
                    entry: self.with_contents(at, id, v.entry)?,
                    last: archive,
                    last_time: time,
                    deleted,
                    versions,
                });
            }
            part.sort_by(|a, b| a.entry.path.cmp(&b.entry.path));
            found.append(&mut part);
        }
        more |= found.len() > search.limit;
        found.truncate(search.limit);
        Ok(SearchResults { found, more })
    }

    fn is_inside(&self, folder: i64, known: &mut HashMap<i64, bool>) -> Result<bool> {
        if let Some(inside) = known.get(&folder) {
            return Ok(*inside);
        }
        let parent = self
            .db
            .prepare_cached("SELECT parent FROM path WHERE id = ?")?
            .query_row([folder], |r| r.get(0))?;
        let inside = self.is_inside(parent, known)?;
        known.insert(folder, inside);
        Ok(inside)
    }
}

/// A word to look for, without regard to upper and lower case.
struct Word {
    lower: String,
    /// The first byte in both cases, for a quick look at plain names.
    first: [u8; 2],
}

impl Word {
    fn new(word: &str) -> Word {
        let lower = word.to_lowercase();
        let first = lower.bytes().next().unwrap_or(0);
        Word {
            first: [first, first.to_ascii_uppercase()],
            lower,
        }
    }

    fn is_in(&self, name: &[u8]) -> bool {
        if name.is_ascii() {
            let want = self.lower.as_bytes();
            return want.len() <= name.len()
                && (0..=name.len() - want.len()).any(|i| {
                    self.first.contains(&name[i])
                        && name[i..i + want.len()].eq_ignore_ascii_case(want)
                });
        }
        String::from_utf8_lossy(name)
            .to_lowercase()
            .contains(&self.lower)
    }
}
