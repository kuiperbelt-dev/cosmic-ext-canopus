//! File contents in the pieces that borg stores, for reading from any place in a file.

use std::collections::{HashMap, HashSet};
use std::ops::ControlFlow;

use crate::contents::{damaged, walk_list};
use crate::index::{At, Index, Stored};
use crate::link::{Link, Wait};
use crate::pack::{self, Bad};
use crate::{ArchiveId, Attributes, BackupPath, Cancel, Error, Kind, Result, Session};

/// Borg's id of a piece of contents. Files with the same contents share pieces.
pub type PieceId = [u8; 32];

/// A piece of a file and how many bytes it has.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Piece {
    pub id: PieceId,
    pub size: u64,
}

/// A small file, which is one piece.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SmallFile {
    pub name: Vec<u8>,
    pub piece: Piece,
}

/// What the index knows about a file's contents.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Contents {
    pub size: u64,
    /// `None` when only the repository can tell, with [`Session::pieces`].
    pub pieces: Option<Vec<Piece>>,
    /// Borg replaced lost pieces by zeros.
    pub damaged: bool,
}

/// How long attributes are waited for at most. Programs ask for them on the way to something else, one file after the
/// other.
const FOR_ATTRIBUTES: std::time::Duration = std::time::Duration::from_secs(10);

impl Index {
    /// Quick, without the repository.
    pub fn contents(&self, archive: ArchiveId, file: &BackupPath) -> Result<Contents> {
        let (_, v) = self.stored_at(self.at(archive)?, file)?;
        if v.entry.kind != Kind::File {
            return Err(Error::NotAFile);
        }
        Ok(Contents {
            size: v.entry.size,
            pieces: known(&v),
            damaged: v.damaged,
        })
    }

    /// The files right in a folder that have one piece of at most `limit` bytes, for reading them together. In the
    /// order of [`Index::list`].
    pub fn small_files(
        &self,
        archive: ArchiveId,
        folder: &BackupPath,
        limit: u64,
    ) -> Result<Vec<SmallFile>> {
        let _same = self.steady()?;
        let at = self.at(archive)?;
        let id = self.path_id(folder)?.ok_or(Error::NoSuchPath)?;
        let (there, _) = self.children(at, id, folder)?;
        let mut out: Vec<SmallFile> = there
            .iter()
            .filter(|(_, v)| v.entry.kind == Kind::File && !v.damaged && v.entry.size <= limit)
            .filter_map(|(_, v)| match known(v)?[..] {
                [piece] => Some(SmallFile {
                    name: v.entry.name().to_vec(),
                    piece,
                }),
                _ => None,
            })
            .collect();
        out.sort_by_cached_key(|f| {
            (
                String::from_utf8_lossy(&f.name).to_lowercase(),
                f.name.clone(),
            )
        });
        Ok(out)
    }

    /// For the files right in a folder that have several names: a number that all names of one file share, by name.
    pub fn shared_names(
        &self,
        archive: ArchiveId,
        folder: &BackupPath,
    ) -> Result<HashMap<Vec<u8>, i64>> {
        let _same = self.steady()?;
        let at = self.at(archive)?;
        let id = self.path_id(folder)?.ok_or(Error::NoSuchPath)?;
        let (there, _) = self.children(at, id, folder)?;
        Ok(there
            .into_iter()
            .filter_map(|(_, v)| Some((v.entry.name().to_vec(), v.link?)))
            .collect())
    }

    /// The same number for one file.
    pub fn shared_name(&self, archive: ArchiveId, file: &BackupPath) -> Result<Option<i64>> {
        Ok(self.stored_at(self.at(archive)?, file)?.1.link)
    }
}

/// The pieces, when the index is enough to tell them.
fn known(v: &Stored) -> Option<Vec<Piece>> {
    if v.partial {
        return None;
    }
    match v.data.as_deref().unwrap_or_default().as_chunks::<32>().0 {
        [] => Some(Vec::new()),
        [id] => Some(vec![Piece {
            id: *id,
            size: v.entry.size,
        }]),
        _ => None,
    }
}

impl Session {
    /// The pieces of a file in their order. For a file of several pieces this reads borg's own entry of it, so it waits
    /// while another program holds the repository.
    pub fn pieces(
        &self,
        archive: ArchiveId,
        file: &BackupPath,
        cancel: &Cancel,
    ) -> Result<Vec<Piece>> {
        let index = Index::open(&self.dirs, &self.location)?;
        let at = index.at(archive)?;
        let (_, v) = index.stored_at(at, file)?;
        if v.entry.kind != Kind::File {
            return Err(Error::NotAFile);
        }
        if let Some(pieces) = known(&v) {
            return Ok(pieces);
        }
        let wait = self.patient(cancel);
        look_up(&self.link, &index, at, archive, file, &v, &wait)
            .map_err(|e| self.missing_or(e, archive, &wait))
    }

    /// The extended attributes and access lists of a file, folder or other entry. None are told where the plain `borg`
    /// command reads the repository. Looks into the repository only for an entry that has something of the kind.
    pub fn attributes(
        &self,
        archive: ArchiveId,
        path: &BackupPath,
        cancel: &Cancel,
    ) -> Result<Attributes> {
        let index = Index::open(&self.dirs, &self.location)?;
        let at = index.at(archive)?;
        let (_, v) = index.stored_at(at, path)?;
        if !index.has_extra(&v)? || self.uses_command() {
            return Ok(Attributes::default());
        }
        let mut wait = self.patient(cancel);
        wait.at_most = Some(
            wait.at_most
                .map_or(FOR_ATTRIBUTES, |w| w.min(FOR_ATTRIBUTES)),
        );
        let read = |item: &pack::Item| pack::attributes(item.raw).map_err(|_| damaged());
        let mut found = None;
        if let Some(data) = at_place(&self.link, &index, at, &v, &wait)? {
            scan(&data, path, &mut found, read)?;
        }
        if found.is_none() {
            walk_list(&self.link, archive, &wait, &mut |data| {
                Ok(ControlFlow::Continue(scan(data, path, &mut found, read)?))
            })
            .map_err(|e| self.missing_or(e, archive, &wait))?;
        }
        found.ok_or_else(damaged)
    }

    /// The contents of pieces, in the order asked for. The repository is held for all of them in one go, so ask for no
    /// more than `pieces_at_once`. Waits while another program holds the repository.
    pub fn fetch_pieces(
        &self,
        archive: ArchiveId,
        pieces: &[PieceId],
        cancel: &Cancel,
    ) -> Result<Vec<Vec<u8>>> {
        let wait = self.patient(cancel);
        let data = self.link.fetch(pieces, &wait);
        self.link.step_aside();
        data.map_err(|e| self.missing_or(e, archive, &wait))
    }

    /// How many pieces of about `size` bytes this connection brings in the time for one request.
    pub fn pieces_at_once(&self, size: u64) -> usize {
        self.link.window(size)
    }

    /// `e`, or that the archive was deleted when that is why its data is not there. Leaves the index as it is.
    fn missing_or(&self, e: Error, archive: ArchiveId, wait: &Wait) -> Error {
        match e {
            Error::Damaged { .. } if self.link.is_gone(archive, wait).unwrap_or(false) => {
                Error::NoSuchArchive(archive)
            }
            e => e,
        }
    }
}

/// The pieces of a file by borg's own entry of it: where the index says that it is, or else from the whole file list.
fn look_up(
    link: &Link,
    index: &Index,
    at: At,
    archive: ArchiveId,
    file: &BackupPath,
    v: &Stored,
    wait: &Wait,
) -> Result<Vec<Piece>> {
    let mut found = None;
    if let Some(data) = at_place(link, index, at, v, wait)? {
        scan(&data, file, &mut found, entry)?;
    }
    by_list(link, archive, file, found, wait)
}

/// The file list from where the index says that the entry of `v` is, when it says so and the piece is still there.
fn at_place(
    link: &Link,
    index: &Index,
    at: At,
    v: &Stored,
    wait: &Wait,
) -> Result<Option<Vec<u8>>> {
    let place = match (v.is_open(), v.piece) {
        _ if v.partial => None,
        (true, _) => index
            .newest_places(at.series, &HashSet::from([v.id]))?
            .remove(&v.id),
        (false, Some(piece)) => Some(index.piece(piece)?),
        (false, None) => None,
    };
    let Some((chunks, start)) = place else {
        return Ok(None);
    };
    match link.fetch(&chunks, wait) {
        Ok(data) => {
            // The start counts from the end of the first piece when the entry lies across two.
            let start = if data.len() > 1 {
                data[0].len().saturating_sub(start)
            } else {
                start
            };
            let data = data.concat();
            Ok(Some(data.get(start..).unwrap_or_default().to_vec()))
        }
        // The piece went with an archive that was removed. This archive has the entry elsewhere.
        Err(Error::Damaged { .. }) => Ok(None),
        Err(e) => Err(e),
    }
}

/// The pieces of a file from the whole file list of the archive, unless `found` has them already.
pub(crate) fn by_list(
    link: &Link,
    archive: ArchiveId,
    file: &BackupPath,
    mut found: Option<Entry>,
    wait: &Wait,
) -> Result<Vec<Piece>> {
    let mut name = file.clone();
    // A further name of a file has no contents, but says which name has them.
    for _ in 0..2 {
        match found.take() {
            Some(Entry::Pieces(pieces)) => return Ok(pieces),
            Some(Entry::Name(first)) => name = first,
            None => {}
        }
        // Read to the end: when a path is there twice, the later entry counts.
        walk_list(link, archive, wait, &mut |data| {
            Ok(ControlFlow::Continue(scan(data, &name, &mut found, entry)?))
        })?;
    }
    match found {
        Some(Entry::Pieces(pieces)) => Ok(pieces),
        _ => Err(damaged()),
    }
}

/// What borg's entry of a file says about its contents.
pub(crate) enum Entry {
    Pieces(Vec<Piece>),
    /// The name of the same file that has the contents.
    Name(BackupPath),
}

/// Looks for `file` in a run of borg's entries, and returns how many bytes of it are whole entries. When a path is there
/// twice, the later one counts. `read` takes from the entry what is wanted.
fn scan<T>(
    data: &[u8],
    file: &BackupPath,
    found: &mut Option<T>,
    read: impl Fn(&pack::Item) -> Result<T>,
) -> Result<usize> {
    let mut at = 0;
    while at < data.len() {
        let item = match pack::item(&data[at..]) {
            Ok(item) => item,
            Err(Bad::Short) => break,
            Err(Bad::Wrong) => return Err(damaged()),
        };
        at += item.raw.len();
        if item.part || BackupPath::new(item.path) != *file {
            continue;
        }
        *found = Some(read(&item)?);
    }
    Ok(at)
}

fn entry(item: &pack::Item) -> Result<Entry> {
    Ok(match (&item.chunks, item.source) {
        (Some(ids), _) => {
            let sizes = pack::piece_sizes(item.raw).map_err(|_| damaged())?;
            let ids = ids.as_chunks::<32>().0.iter();
            let pieces = ids.zip(sizes).map(|(id, size)| Piece { id: *id, size });
            Entry::Pieces(pieces.collect())
        }
        (None, Some(first)) => Entry::Name(BackupPath::new(first)),
        (None, None) => Entry::Pieces(Vec::new()),
    })
}
