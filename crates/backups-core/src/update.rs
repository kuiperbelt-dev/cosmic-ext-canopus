//! Bringing the index up to date with the repository.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::sync::mpsc;
use std::time::{Duration, SystemTime};

use crate::adding::{Adding, Stretch};
use crate::command::Plain;
use crate::giving_way::GivingWay;
use crate::link::{ArchiveInfo, ChunkId, Link, Wait};
use crate::pack::{self, Bad};
use crate::store::{Known, Row, Store, is_checkpoint, list_digest};
use crate::{ArchiveId, Cancel, Error, Progress, Result, SeriesId, Updated};

/// Pieces of a file list that may wait to be read, about 64 kB each.
const AHEAD: usize = 64;
/// How large a piece of a file list is taken for before any was seen.
const PIECE: u64 = 64 * 1024;

/// How the repository is read.
pub(crate) enum Source<'a> {
    Modules(&'a Link),
    Command(&'a Plain),
}

/// Gives the processor and the disk to everything else first, from now on, for the calling thread.
fn give_way() {
    const WHO_PROCESS: libc::c_int = 1;
    const IDLE: libc::c_int = 3 << 13;
    // SAFETY: plain calls on numbers. When one fails, the priority stays as it was.
    unsafe {
        libc::setpriority(libc::PRIO_PROCESS, 0, 19);
        libc::syscall(libc::SYS_ioprio_set, WHO_PROCESS, 0, IDLE);
    }
}

type Report<'a> = RefCell<&'a mut dyn FnMut(Progress)>;

pub(crate) fn update(
    source: &Source,
    giving: &GivingWay,
    mut store: Store,
    limit: Option<usize>,
    cancel: &Cancel,
    progress: &mut dyn FnMut(Progress),
) -> Result<Updated> {
    let progress: Report = RefCell::new(progress);
    let notice = |since| (progress.borrow_mut())(Progress::WaitingForLock { since });
    let wait = Wait {
        cancel,
        at_most: None,
        notice: &notice,
        long: false,
    };
    let mut done = Updated {
        removed: refresh(source, giving, &mut store, &wait)?,
        ..Updated::default()
    };

    let known = store.known()?;
    let mut waiting = plan(&known, &store.failed()?).len();
    (progress.borrow_mut())(Progress::Listed {
        archives: known.len(),
        waiting,
    });
    // What follows can take long, and makes room for a backup that is due.
    let wait = Wait { long: true, ..wait };
    let mut tried: HashSet<ArchiveId> = HashSet::new();
    let mut restarted: HashSet<SeriesId> = HashSet::new();
    loop {
        // Planned again each time: a restart of a series changes what comes next.
        let known = store.known()?;
        let queue = plan(&known, &store.failed()?);
        let left: Vec<_> = queue
            .into_iter()
            .filter(|k| !tried.contains(&k.id))
            .collect();
        waiting = left.len();
        let Some(next) = left.first() else { break };
        if limit.is_some_and(|l| tried.len() >= l) {
            break;
        }
        if cancel.is_canceled() {
            return Err(Error::Canceled);
        }
        // Only the very first backup is one that somebody waits for, to see anything at all.
        // The reader keeps the usual priority: a process that holds borg's lock must not wait for others. borg itself
        // does not get through its list while we are slow to read it, so this thread stays as it is then.
        if let Source::Modules(_) = source
            && known.iter().any(|k| k.n.is_some())
        {
            give_way();
        }
        let added = match source {
            Source::Modules(link) => add(link, &mut store, next, &wait, &progress),
            Source::Command(plain) => add_plain(plain, &mut store, next, &wait),
        };
        match added {
            Ok(true) => {
                store.tidy();
                tried.insert(next.id);
                done.indexed += 1;
                (progress.borrow_mut())(Progress::Ready {
                    archive: next.id,
                    waiting: waiting - 1,
                });
            }
            Ok(false) => {
                // It belongs between archives that are indexed. That is rare, and reading the series again is quick.
                if !restarted.insert(next.series) {
                    return Err(Error::Index("the archives have no order".into()));
                }
                store.restart(next.series)?;
            }
            Err(Error::Damaged { .. }) if is_gone(source, next.id, &wait)? => {
                done.removed += refresh(source, giving, &mut store, &wait)?;
            }
            Err(e @ (Error::Damaged { .. } | Error::NoSuchArchive(_))) => {
                tried.insert(next.id);
                store.set_failed(next.id)?;
                done.failed += 1;
                (progress.borrow_mut())(Progress::Failed {
                    archive: next.id,
                    code: e.code(),
                });
            }
            Err(e) => return Err(e),
        }
    }
    done.waiting = waiting;
    Ok(done)
}

fn is_gone(source: &Source, id: ArchiveId, wait: &Wait) -> Result<bool> {
    match source {
        Source::Modules(link) => link.is_gone(id, wait),
        // The command says by itself that there is no such archive.
        Source::Command(_) => Ok(false),
    }
}

/// Makes the list of archives in the index the one of the repository. Returns how many went.
pub(crate) fn refresh(
    source: &Source,
    giving: &GivingWay,
    store: &mut Store,
    wait: &Wait,
) -> Result<usize> {
    let transaction = giving.transaction();
    let mut hosts: HashMap<ArchiveId, (String, String)> = HashMap::new();
    let mut present: Vec<ArchiveInfo> = Vec::new();
    match source {
        Source::Modules(link) => {
            let (repository, archives) = link.archives(wait)?;
            store.belongs_to(&repository)?;
            present = archives;
        }
        Source::Command(plain) => {
            for (info, host, user) in plain.archives(wait)? {
                hosts.insert(info.id, (host, user));
                present.push(info);
            }
        }
    }
    present.retain(|a| !is_checkpoint(&a.name));
    let here: HashSet<ArchiveId> = present.iter().map(|a| a.id).collect();
    let known: HashSet<ArchiveId> = store.known()?.iter().map(|k| k.id).collect();
    let gone: Vec<ArchiveId> = known.difference(&here).copied().collect();
    let newest = present.iter().max_by_key(|a| a.time).map(|a| (a.id, a.end));
    let mut newest_end = newest.and_then(|(_, end)| end);
    for a in present.iter().filter(|a| !known.contains(&a.id)) {
        if let Some((host, user)) = hosts.get(&a.id) {
            store.add(a.id, &a.name, a.time, host, user, None)?;
            continue;
        }
        let Source::Modules(link) = source else {
            continue;
        };
        match link.archive(a.id, wait) {
            Ok(meta) => {
                if newest.is_some_and(|(id, _)| id == a.id) {
                    newest_end = meta.end;
                }
                let list = list_digest(&meta.items);
                if !store.renamed(&gone, a.id, &a.name, a.time, &list)? {
                    store.add(a.id, &a.name, a.time, &meta.host, &meta.user, Some(&list))?;
                }
            }
            Err(Error::Damaged { .. }) if link.is_gone(a.id, wait)? => {}
            Err(Error::Damaged { .. }) => {
                store.add(a.id, &a.name, a.time, "", "", None)?;
                store.set_failed(a.id)?;
            }
            Err(e) => return Err(e),
        }
    }
    let gone: Vec<ArchiveId> = store
        .known()?
        .iter()
        .map(|k| k.id)
        .filter(|id| !here.contains(id))
        .collect();
    if !gone.is_empty() {
        store.remove(&gone)?;
    }
    if newest_end.is_none()
        && giving.counts_from_end()
        && let Source::Modules(link) = source
        && let Some((id, _)) = newest
    {
        newest_end = match link.archive(id, wait) {
            Ok(meta) => meta.end,
            // Its start has to do.
            Err(Error::Damaged { .. }) => None,
            Err(e) => return Err(e),
        };
    }
    let times = present.iter().map(|a| a.time).collect();
    giving.listed(times, newest_end, transaction);
    Ok(gone.len())
}

/// The archives still to be read, in the order to read them. In each series the newer ones come first, from the known
/// ones up, since each is told by its neighbor; then the older ones, newest first over all series.
fn plan(known: &[Known], failed: &HashSet<ArchiveId>) -> Vec<Known> {
    let mut by_series: HashMap<SeriesId, Vec<&Known>> = HashMap::new();
    for k in known {
        by_series.entry(k.series).or_default().push(k);
    }
    let mut series: Vec<Vec<&Known>> = by_series.into_values().collect();
    series.sort_by_key(|s| std::cmp::Reverse(s.last().map(|k| (k.time, k.name.clone()))));
    let (mut first, mut later): (Vec<&Known>, Vec<&Known>) = Default::default();
    for s in &series {
        let oldest = s.iter().position(|k| k.n.is_some());
        let newest = s.iter().rposition(|k| k.n.is_some());
        let (Some(oldest), Some(newest)) = (oldest, newest) else {
            first.extend(s.last());
            later.extend(&s[..s.len() - 1]);
            continue;
        };
        // One that could not be read before would need the whole series again, for nothing if it fails once more.
        first.extend(
            s[oldest..newest]
                .iter()
                .filter(|k| k.n.is_none() && !failed.contains(&k.id)),
        );
        first.extend(&s[newest + 1..]);
        later.extend(&s[..oldest]);
    }
    later.sort_by(|a, b| (b.time, &b.name).cmp(&(a.time, &a.name)));
    first.into_iter().chain(later).cloned().collect()
}

enum Piece {
    Data(ChunkId, Vec<u8>),
    Waiting(SystemTime),
    Failed(Error),
}

/// Reads an archive's file list and adds it. False when it has no place at an end of its series.
fn add(
    link: &Link,
    store: &mut Store,
    archive: &Known,
    wait: &Wait,
    progress: &Report,
) -> Result<bool> {
    let items = link.archive(archive.id, wait)?.items;
    let Some(mut adding) = store.begin(archive.id)? else {
        return Ok(false);
    };
    let mut seen = HashSet::new();
    let need: Vec<ChunkId> = items
        .iter()
        .filter(|i| adding.head(i).is_none() && seen.insert(**i))
        .copied()
        .collect();
    let cancel = wait.cancel;
    let result = std::thread::scope(|scope| {
        let (send, receive) = mpsc::sync_channel::<Piece>(AHEAD);
        scope.spawn(|| {
            let send = send;
            let notice = |since| drop(send.try_send(Piece::Waiting(since)));
            let wait = Wait {
                cancel,
                at_most: None,
                notice: &notice,
                long: true,
            };
            let mut left = &need[..];
            let mut size = PIECE;
            while !left.is_empty() {
                let (ids, then) = left.split_at(link.window(size).min(left.len()));
                left = then;
                match link.fetch(ids, &wait) {
                    Ok(data) => {
                        size = data.iter().map(|d| d.len() as u64).sum::<u64>() / ids.len() as u64;
                        for (id, data) in ids.iter().zip(data) {
                            if send.send(Piece::Data(*id, data)).is_err() {
                                return;
                            }
                        }
                    }
                    Err(e) => {
                        let _ = send.send(Piece::Failed(e));
                        return;
                    }
                }
                link.step_aside();
            }
        });
        let mut done = 0;
        let mut next = |id: &ChunkId| -> Result<Vec<u8>> {
            loop {
                match receive.recv_timeout(Duration::from_secs(600)) {
                    Ok(Piece::Data(got, data)) if got == *id => {
                        done += 1;
                        if done % 32 == 0 {
                            (progress.borrow_mut())(Progress::Reading {
                                archive: archive.id,
                                done,
                                total: need.len() as u64,
                            });
                        }
                        return Ok(data);
                    }
                    Ok(Piece::Waiting(since)) => {
                        (progress.borrow_mut())(Progress::WaitingForLock { since })
                    }
                    Ok(Piece::Failed(e)) => return Err(e),
                    Ok(Piece::Data(..)) | Err(_) => {
                        return Err(Error::ServerAway {
                            detail: "the reader stopped".into(),
                        });
                    }
                }
            }
        };
        walk(&mut adding, &items, &need, &mut next, &|id| {
            Ok(link.fetch(&[*id], wait)?.remove(0))
        })
    });
    result?;
    adding.finish(Some(&list_digest(&items)))?;
    Ok(true)
}

/// Goes through the pieces of a file list. `next` gives the pieces in `need`, in that order; `again` gets any other.
fn walk(
    adding: &mut Adding,
    items: &[ChunkId],
    need: &[ChunkId],
    next: &mut dyn FnMut(&ChunkId) -> Result<Vec<u8>>,
    again: &dyn Fn(&ChunkId) -> Result<Vec<u8>>,
) -> Result<()> {
    let bad = || Error::Damaged {
        detail: "the file list of a backup cannot be read".into(),
    };
    let mut need = need.iter().peekable();
    // The start of an entry that goes on in the next piece, the pieces it is in, and how much of the first is its own.
    let mut open: Vec<u8> = Vec::new();
    let mut open_in: Vec<ChunkId> = Vec::new();
    let mut open_len = 0;
    for id in items {
        let mut data: Option<Vec<u8>> = None;
        if need.peek() == Some(&id) {
            need.next();
            data = Some(next(id)?);
        }
        let mut start = 0;
        if !open.is_empty() {
            let before = open.len();
            open_in.push(*id);
            let head = match &data {
                Some(d) => d,
                None => adding.head(id).unwrap_or_default(),
            };
            open.extend_from_slice(head);
            if data.is_none() && matches!(pack::item(&open), Err(Bad::Short)) {
                let whole = again(id)?;
                open.truncate(before);
                open.extend_from_slice(&whole);
                data = Some(whole);
            }
            let item = match pack::item(&open) {
                Ok(item) => item,
                Err(Bad::Short) => continue,
                Err(Bad::Wrong) => return Err(bad()),
            };
            start = item.raw.len().checked_sub(before).ok_or_else(bad)?;
            if !item.part {
                let piece = adding.piece(&open_in, open_len)?;
                if let Some(v) = adding.row(&Row::of(&item), Some(piece), true)? {
                    adding.keep_across(v);
                }
            }
        }
        let rest = match adding.reuse(id, start) {
            Some(rest) => rest,
            None => {
                let data = match data {
                    Some(data) => data,
                    None => again(id)?,
                };
                stretch(adding, *id, start, &data)?.ok_or_else(bad)?
            }
        };
        open_len = rest.len();
        open = rest;
        open_in = vec![*id];
    }
    if open.is_empty() { Ok(()) } else { Err(bad()) }
}

/// Adds the entries of one piece from `start` on. Returns the bytes left at the end; `None` when they make no sense.
fn stretch(
    adding: &mut Adding,
    chunk: ChunkId,
    start: usize,
    data: &[u8],
) -> Result<Option<Vec<u8>>> {
    let piece = adding.piece(&[chunk], start)?;
    let mut versions = Vec::new();
    let mut at = start;
    while at < data.len() {
        match pack::item(&data[at..]) {
            Ok(item) => {
                at += item.raw.len();
                if !item.part {
                    versions.extend(adding.row(&Row::of(&item), Some(piece), false)?);
                }
            }
            Err(Bad::Short) => break,
            Err(Bad::Wrong) => return Ok(None),
        }
    }
    let rest = data.get(at..).unwrap_or_default().to_vec();
    adding.keep(Stretch {
        chunk,
        start: Some(start),
        head: data[..start].to_vec(),
        rest: rest.clone(),
        versions,
    });
    Ok(Some(rest))
}

fn add_plain(plain: &Plain, store: &mut Store, archive: &Known, wait: &Wait) -> Result<bool> {
    let Some(mut adding) = store.begin(archive.id)? else {
        return Ok(false);
    };
    let mut versions = Vec::new();
    plain.files(&archive.name, wait, &mut |row| {
        versions.extend(adding.row(&row, None, false)?);
        Ok(())
    })?;
    // There are no pieces here, so the whole archive is one that no other archive has.
    adding.keep(Stretch {
        chunk: archive.id.0,
        start: None,
        head: Vec::new(),
        rest: Vec::new(),
        versions,
    });
    adding.finish(None)?;
    Ok(true)
}
