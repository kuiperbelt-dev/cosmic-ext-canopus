//! Carrying out a plan.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};

use backups_core::{
    AppDirs, ArchiveId, BackupPath, Cancel, Error, ExtractProgress, Extracted, Kind, NotExtracted,
    Result, Session,
};

use crate::copy::copy_tree;
use crate::fsat::{
    Dir, file_system, labeled, move_new, moves_safely, sync_filesystem, sync_folder,
};
use crate::journal::{self, Journal, Line, Stamp, bytes};
use crate::plan::under;
use crate::staging::{self, Staging};
use crate::trash::Trash;
use crate::{
    Blocked, Choice, Done, Failure, Item, LastRestore, Outcome, PART, PART_FILES, Plan, Report,
    RestoreProgress, Undone,
};

/// What gets files out of a backup: the [`Session`].
pub trait Extract {
    fn extract(
        &self,
        archive: ArchiveId,
        paths: &[BackupPath],
        staging: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(ExtractProgress),
    ) -> Result<Extracted>;
}

impl Extract for Session {
    fn extract(
        &self,
        archive: ArchiveId,
        paths: &[BackupPath],
        staging: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(ExtractProgress),
    ) -> Result<Extracted> {
        Session::extract(self, archive, paths, staging, cancel, progress)
    }
}

/// What a second extract got, for something whose name the disk took for another one's.
struct Again {
    /// The item it belongs to.
    item: usize,
    path: BackupPath,
    /// Whether `path` itself is the name that was taken, so that it needs a new one.
    taken: bool,
    staging: Staging,
    failed: Vec<NotExtracted>,
}

/// What one run keeps as it places items.
struct Placing<'a> {
    in_parts: bool,
    label: &'a str,
    cancel: &'a Cancel,
    journal: Journal<'a>,
    made: Vec<Made>,
    /// The inodes of what this run has put in place.
    ours: HashSet<u64>,
}

/// The first part of `path` that `files` has only under another spelling: a disk that ignores case took its name for
/// one that was there. Parts above what was asked for count too, such as the folder of a single file.
fn taken_name(files: &Path, path: &BackupPath) -> Option<BackupPath> {
    let mut at = BackupPath::root();
    for part in path.parts() {
        at = at.join(part);
        let (dir, _) = staged(files, &at)?;
        let listed = fs::read_dir(dir.path())
            .ok()?
            .any(|e| e.is_ok_and(|e| e.file_name().as_bytes() == part));
        if !listed {
            return Some(at);
        }
    }
    None
}

/// What was not extracted only because a name was taken, without what is inside another of these.
fn collisions(files: &Path, failed: &[NotExtracted]) -> Vec<BackupPath> {
    let mut found: Vec<BackupPath> = failed
        .iter()
        .filter(|f| !f.left)
        .filter_map(|f| taken_name(files, &f.path))
        .collect();
    found.sort_by(|a, b| a.parts().cmp(b.parts()));
    found.dedup_by(|next, kept| next.is_in(kept));
    found
}

/// Removes what an extract left of something it could not finish: a file or link, or a folder that is empty. A folder
/// with things in it stays, as those are whole.
fn remove_left(files: &Path, path: &BackupPath) -> io::Result<()> {
    let Some((_dir, at)) = staged(files, path) else {
        return Ok(());
    };
    if !fs::symlink_metadata(&at)?.is_dir() {
        return fs::remove_file(at);
    }
    match fs::remove_dir(at) {
        Err(e) if e.kind() != io::ErrorKind::DirectoryNotEmpty => Err(e),
        _ => Ok(()),
    }
}

/// Puts something beside what has its name, with `put` moving it to each new name tried.
fn under_new_name(
    name: &OsStr,
    label: &str,
    folder: bool,
    mut put: impl FnMut(&OsStr) -> io::Result<()>,
) -> std::result::Result<OsString, Failure> {
    for n in 1..10_000 {
        let new = labeled(name, label, n, folder);
        match put(&new) {
            Ok(()) => return Ok(new),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(io_failure(e)),
        }
    }
    Err(Failure::Changed)
}

/// Whether two files hold the same bytes.
fn same_contents(a: &Path, b: &Path) -> bool {
    let open = |p: &Path| {
        let m = fs::symlink_metadata(p).ok()?;
        m.is_file().then_some(())?;
        Some((File::open(p).ok()?, m.len()))
    };
    let (Some((mut a, size)), Some((mut b, other))) = (open(a), open(b)) else {
        return false;
    };
    if size != other {
        return false;
    }
    let (mut left, mut right) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let Ok(n) = a.read(&mut left) else {
            return false;
        };
        if n == 0 {
            return true;
        }
        if b.read_exact(&mut right[..n]).is_err() || left[..n] != right[..n] {
            return false;
        }
    }
}

/// The items to be restored, a part after the other. Without `in_parts` they are one part.
fn parts(plan: &Plan) -> Vec<Vec<usize>> {
    let mut parts = vec![Vec::new()];
    let (mut size, mut files) = (0, 0);
    for (n, item) in plan.items.iter().enumerate() {
        if item.blocked.is_some() || !Plan::takes(item) {
            continue;
        }
        let full = size + item.size > PART || files + item.files > PART_FILES;
        if plan.in_parts && full && files > 0 {
            parts.push(Vec::new());
            (size, files) = (0, 0);
        }
        size += item.size;
        files += item.files;
        if let Some(part) = parts.last_mut() {
            part.push(n);
        }
    }
    parts
}

/// Says in the journal what is about to be put at `dest`, moves it from `from` to `to`, and says that it did.
fn put_noted(placing: &mut Placing, from: &Path, to: &Path, dest: &Path) -> io::Result<()> {
    let ino = fs::symlink_metadata(from)?.ino();
    let stamp = Stamp::of(from)?;
    let disk = file_system(to.parent().unwrap_or(to))?;
    let dest = bytes(dest);
    placing.journal.add(Line::AboutPlace {
        dest: dest.clone(),
        ino,
        stamp,
        disk,
    })?;
    if let Err(e) = move_new(from, to) {
        let _ = placing.journal.add(Line::NotDone(dest));
        return Err(e);
    }
    placing.ours.insert(ino);
    // Without this line, the disk itself still says that the move was made.
    let _ = placing.journal.add(Line::Placed(dest, stamp));
    Ok(())
}

/// Runs plans. Blocks, so call it from its own thread.
pub struct Restorer {
    state: PathBuf,
    trash: Trash,
}

fn outcome(item: &Item, done: Done) -> Outcome {
    Outcome {
        path: item.path.clone(),
        dest: item.dest.clone(),
        trashed: None,
        done,
    }
}

fn failed(item: &Item, why: Failure) -> Outcome {
    outcome(item, Done::Failed(why))
}

fn io_failure(e: io::Error) -> Failure {
    Failure::Io(e.to_string())
}

/// The names from the item's base folder to the folder it goes into. `None` if the destination leads elsewhere.
fn way(item: &Item) -> Option<Vec<&OsStr>> {
    item.dest
        .parent()?
        .strip_prefix(&item.base)
        .ok()?
        .components()
        .map(|c| match c {
            Component::Normal(name) => Some(name),
            _ => None,
        })
        .collect()
}

/// The deepest folder on the way that is there now, opened without following anything below the base.
fn deepest(item: &Item) -> io::Result<(Dir, PathBuf)> {
    let mut dir = Dir::open(&item.base)?;
    let mut path = item.base.clone();
    for name in way(item).ok_or(io::ErrorKind::InvalidInput)? {
        match dir.child(name) {
            Ok(next) => dir = next,
            Err(_) => break,
        }
        path.push(name);
    }
    Ok((dir, path))
}

/// A folder made on the way, held open, with the permissions it is to have once everything is in it.
type Made = (Dir, u32);

/// Opens the folder the item goes into, making what is missing. Nothing below the base is followed. What is made is
/// for the user alone until it gets the permissions the archive has for it.
fn folder_for(
    item: &Item,
    journal: &mut Journal,
    made: &mut Vec<Made>,
) -> std::result::Result<Dir, Failure> {
    let mut dir = Dir::open(&item.base).map_err(io_failure)?;
    let mut path = item.base.clone();
    let way = way(item).ok_or(Failure::Blocked(Blocked::BadName))?;
    for (n, name) in way.iter().enumerate() {
        let mut new = false;
        path.push(name);
        match dir.stat(name).map_err(io_failure)? {
            Some(m) if m.is_symlink() => return Err(Failure::LinkInTheWay),
            Some(m) if !m.is_dir() => return Err(Failure::Changed),
            Some(_) => {}
            None => {
                DirBuilder::new()
                    .mode(0o700)
                    .create(dir.at(name))
                    .map_err(io_failure)?;
                new = true;
                sync_folder(&dir.path());
                journal
                    .add(Line::Folder(bytes(&path)))
                    .map_err(io_failure)?;
            }
        }
        dir = dir.child(name).map_err(io_failure)?;
        // The folder is `way.len() - 1 - n` above the one the item is in.
        if new && let Some(Some(mode)) = item.folder_modes.get(way.len() - 1 - n) {
            made.push((dir.child(OsStr::new(".")).map_err(io_failure)?, *mode));
        }
    }
    Ok(dir)
}

/// Finds a staged file, going through real folders only.
fn staged(files: &Path, path: &BackupPath) -> Option<(Dir, PathBuf)> {
    let mut dir = Dir::open(files).ok()?;
    let mut parts: Vec<&[u8]> = path.parts().collect();
    let name = OsStr::from_bytes(parts.pop()?);
    for part in parts {
        let part = OsStr::from_bytes(part);
        dir = dir.child(part).ok()?;
    }
    dir.stat(name).ok()??;
    // Moving something out takes write permission in the folder, which an extractor may not have left.
    let mode = fs::metadata(dir.path()).ok()?.mode() & 0o7777;
    if mode & 0o700 != 0o700 {
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode | 0o700)).ok()?;
    }
    let at = dir.at(name);
    Some((dir, at))
}

/// Takes the set-user-ID and set-group-ID bits off every file. A restored program never runs as anyone but the one who
/// starts it. Folders keep their set-group-ID bit, which only says which group new files get.
fn strip_set_id(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    let mode = m.mode() & 0o7777;
    if m.is_file() && mode & 0o6000 != 0 {
        fs::set_permissions(path, fs::Permissions::from_mode(mode & !0o6000))?;
    } else if m.is_dir() {
        if mode & 0o500 != 0o500 {
            fs::set_permissions(path, fs::Permissions::from_mode(mode | 0o500))?;
        }
        for entry in fs::read_dir(path)? {
            strip_set_id(&entry?.path())?;
        }
        if mode & 0o500 != 0o500 {
            fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
        }
    }
    Ok(())
}

impl Restorer {
    /// Notes go below the app's data folder, replaced files to the Trash in `data_home` (`XDG_DATA_HOME`).
    pub fn new(dirs: &AppDirs, data_home: PathBuf) -> Restorer {
        Restorer {
            state: dirs.data.join("restore"),
            trash: Trash { data_home },
        }
    }

    /// Removes staging folders that a crash left behind. Call once at start. Returns how many.
    pub fn clean_up(&self) -> usize {
        // What cannot be written now is still worked out by `last`.
        let _ = journal::settle(&self.state);
        staging::clean_up(&self.state)
    }

    /// What the last restore did.
    pub fn last(&self) -> Result<Option<LastRestore>> {
        Ok(journal::read(&self.state)?)
    }

    /// Takes the last restore back: what it put in place goes to the Trash, what it replaced comes back, and folders
    /// it made are removed when they are empty. Nothing is deleted or overwritten. What was changed since it was
    /// restored (`LastRestore::edited`) moves only with `edited_too`; otherwise it stays, and so does what it
    /// replaced, in the Trash. What fails or stays can be undone later.
    pub fn undo(&self, edited_too: bool) -> Result<Undone> {
        let mut undone = Undone::default();
        // What the disks show of a cut-off restore is written down first: only what is written can be kept.
        journal::settle(&self.state)?;
        let Some(last) = self.last()? else {
            return Ok(undone);
        };
        undone.undecided = last.undecided.clone();
        let mut left = LastRestore {
            undecided: last.undecided.clone(),
            ..LastRestore::default()
        };
        for path in last.placed.iter().rev() {
            if fs::symlink_metadata(path).is_err() {
                continue;
            }
            if !edited_too && last.edited.contains(path) {
                undone.kept.push(path.clone());
                left.placed.push(path.clone());
                continue;
            }
            match self.trash.put(path, path, &mut |_| Ok(())) {
                Ok(_) => undone.removed += 1,
                Err(e) => {
                    undone.failed.push((path.clone(), e.to_string()));
                    left.placed.push(path.clone());
                }
            }
        }
        for (from, trashed) in last.trashed.iter().rev() {
            if undone.kept.contains(from) {
                left.trashed.push((from.clone(), trashed.clone()));
                continue;
            }
            match self.trash.take_back(trashed, from) {
                Ok(()) => undone.brought_back += 1,
                Err(e) => {
                    undone.failed.push((from.clone(), e.to_string()));
                    left.trashed.push((from.clone(), trashed.clone()));
                }
            }
        }
        for folder in last.folders.iter().rev() {
            // Fails, and should, when something else is in it.
            let _ = fs::remove_dir(folder);
        }
        journal::keep(&self.state, &left)?;
        Ok(undone)
    }

    /// Carries out a plan.
    ///
    /// Everything is first extracted into private folders on the disks it goes to; an error until then changes
    /// nothing and is returned. Then one item at a time is moved into place with a rename that never overwrites, so
    /// each is there in full or not at all. What the choice says to replace goes to the Trash first; if it cannot, it
    /// stays and the item fails. Files belong to the user who restores them, and lose their set-ID bits.
    pub fn run(
        &self,
        source: &dyn Extract,
        plan: &Plan,
        cancel: &Cancel,
        progress: &mut dyn FnMut(RestoreProgress),
    ) -> Result<Report> {
        let mut outcomes: Vec<Vec<Outcome>> = vec![Vec::new(); plan.items.len()];
        for (n, item) in plan.items.iter().enumerate() {
            if let Some(why) = item.blocked {
                outcomes[n].push(failed(item, Failure::Blocked(why)));
            } else if !Plan::takes(item) {
                outcomes[n].push(outcome(item, Done::Skipped));
            }
        }
        let parts = parts(plan);
        let taken = |i: &&Item| i.blocked.is_none() && Plan::takes(i);
        let files_in_all = plan.items.iter().filter(taken).map(|i| i.files).sum();
        let bytes_in_all = plan.size();
        // What the parts before this one have extracted.
        let (mut files_before, mut bytes_before) = (0, 0);
        let several = parts.len() > 1;
        let mut placing = Placing {
            in_parts: plan.in_parts,
            label: &plan.label,
            cancel,
            journal: Journal::new(&self.state, &plan.key, plan.goes_on),
            made: Vec::new(),
            ours: HashSet::new(),
        };
        let mut canceled = false;
        for (before, part) in parts.iter().enumerate() {
            let mut report = |mut p| {
                match &mut p {
                    RestoreProgress::Extracting(ExtractProgress::Files {
                        done,
                        total,
                        bytes,
                        total_bytes,
                    }) if several => {
                        (*done, *total) = (*done + files_before, files_in_all);
                        (*bytes, *total_bytes) = (*bytes + bytes_before, bytes_in_all);
                    }
                    // Between two parts it says nothing: the bar is that of the whole.
                    RestoreProgress::Placing { .. } if several => return,
                    _ => {}
                }
                progress(p);
            };
            match self.part(source, plan, part, &mut placing, &mut report, &mut outcomes) {
                Ok(stopped) => canceled |= stopped,
                Err(Error::Canceled) => canceled = true,
                // What is in place stays and is told of; the rest says why it did not come.
                Err(e) if before > 0 => {
                    let why = e.to_string();
                    for (n, item) in plan.items.iter().enumerate() {
                        if outcomes[n].is_empty() {
                            outcomes[n].push(failed(item, Failure::Io(why.clone())));
                        }
                    }
                    break;
                }
                Err(e) => return Err(e),
            }
            if canceled {
                break;
            }
            files_before += part.iter().map(|n| plan.items[*n].files).sum::<u64>();
            bytes_before += part.iter().map(|n| plan.items[*n].size).sum::<u64>();
        }
        // The deepest first: a folder without write permission is closed after what is in it.
        for (folder, mode) in placing.made.iter().rev() {
            let _ = fs::set_permissions(folder.path(), fs::Permissions::from_mode(mode & !0o4000));
        }
        for (n, item) in plan.items.iter().enumerate() {
            if outcomes[n].is_empty() {
                outcomes[n].push(outcome(item, Done::NotDone));
            }
        }
        if !canceled {
            // Without this line a later restore of the same key counts as going on with this one.
            let _ = placing.journal.end();
        }
        Ok(Report {
            outcomes: outcomes.into_iter().flatten().collect(),
            canceled,
        })
    }

    /// Extracts and places the items of `part`. True when it was canceled while placing.
    fn part(
        &self,
        source: &dyn Extract,
        plan: &Plan,
        part: &[usize],
        placing: &mut Placing,
        progress: &mut dyn FnMut(RestoreProgress),
        outcomes: &mut [Vec<Outcome>],
    ) -> Result<bool> {
        let cancel = placing.cancel;
        // Items by the disk they go to, with the folder its staging goes into.
        let mut disks: HashMap<u64, (PathBuf, Vec<usize>)> = HashMap::new();
        for &n in part {
            let item = &plan.items[n];
            match deepest(item).and_then(|(dir, path)| Ok((dir.device()?, path))) {
                Ok((device, path)) => {
                    let disk = disks.entry(device).or_insert((path, Vec::new()));
                    disk.1.push(n);
                }
                Err(e) => outcomes[n].push(failed(item, io_failure(e))),
            }
        }
        let mut areas: Vec<(Staging, Vec<usize>, Extracted)> = Vec::new();
        let mut again: Vec<Again> = Vec::new();
        let mut result = Ok(());
        let mut canceled = false;
        let mut extract = |paths: &[BackupPath], staging: &Staging| {
            let extracted =
                source.extract(plan.archive, paths, &staging.files(), cancel, &mut |p| {
                    progress(RestoreProgress::Extracting(p))
                });
            // What was extracted is on the disk before any of it is moved.
            extracted.and_then(|e| {
                sync_filesystem(&staging.files())?;
                Ok(e)
            })
        };
        for (parent, items) in disks.into_values() {
            if cancel.is_canceled() {
                result = Err(Error::Canceled);
                break;
            }
            let staging = match Staging::create(&self.state, &parent) {
                Ok(staging) => staging,
                Err(e) => {
                    let why = e.to_string();
                    for n in items {
                        outcomes[n].push(failed(&plan.items[n], Failure::Io(why.clone())));
                    }
                    continue;
                }
            };
            // Found out before the time and space of an extract are spent.
            let cannot = match moves_safely(&staging.files()) {
                Ok(true) => None,
                Ok(false) => Some(Failure::CannotMoveSafely),
                Err(e) => Some(io_failure(e)),
            };
            if let Some(why) = cannot {
                let _ = staging.remove();
                for n in items {
                    outcomes[n].push(failed(&plan.items[n], why.clone()));
                }
                continue;
            }
            let paths: Vec<BackupPath> =
                items.iter().map(|n| plan.items[*n].path.clone()).collect();
            let extracted = match extract(&paths, &staging) {
                Ok(extracted) => extracted,
                Err(e) => {
                    let _ = staging.remove();
                    result = Err(e);
                    break;
                }
            };

            // Where the disk took two names for one, the second is extracted by itself, to get another name.
            let mut wanted: Vec<(usize, BackupPath, bool)> = Vec::new();
            let want = |wanted: &mut Vec<_>, n: usize, taken: Vec<BackupPath>| {
                let item = &plan.items[n].path;
                for path in taken {
                    if item.is_in(&path) {
                        wanted.push((n, item.clone(), *item == path));
                    } else if path.is_in(item) {
                        wanted.push((n, path, true));
                    }
                }
            };
            let taken = collisions(&staging.files(), &extracted.failed);
            for &n in &items {
                want(&mut wanted, n, taken.clone());
            }
            areas.push((staging, items, extracted));
            while let Some((n, path, taken)) = wanted.pop() {
                let second = Staging::create(&self.state, &parent)
                    .map_err(Error::Io)
                    .and_then(
                        |staging| match extract(std::slice::from_ref(&path), &staging) {
                            Ok(extracted) => Ok((staging, extracted)),
                            Err(e) => {
                                let _ = staging.remove();
                                Err(e)
                            }
                        },
                    );
                match second {
                    Ok((staging, extracted)) => {
                        let mut deeper = collisions(&staging.files(), &extracted.failed);
                        deeper.retain(|p| *p != path);
                        want(&mut wanted, n, deeper);
                        again.push(Again {
                            item: n,
                            path,
                            taken,
                            staging,
                            failed: extracted.failed,
                        });
                    }
                    Err(e) => {
                        result = Err(e);
                        break;
                    }
                }
            }
            if result.is_err() {
                break;
            }
        }

        match result {
            Err(Error::Canceled) => canceled = true,
            Err(e) => {
                let staged = areas.into_iter().map(|a| a.0);
                for staging in staged.chain(again.into_iter().map(|a| a.staging)) {
                    let _ = staging.remove();
                }
                return Err(e);
            }
            Ok(()) => {}
        }

        let total = areas.iter().map(|a| a.1.len()).sum();
        let mut done = 0;
        for (staging, items, extracted) in &areas {
            for &n in items {
                canceled |= cancel.is_canceled();
                if canceled {
                    break;
                }
                progress(RestoreProgress::Placing { done, total });
                let again: Vec<&Again> = again.iter().filter(|a| a.item == n).collect();
                self.one(
                    &plan.items[n],
                    (&staging.files(), &extracted.failed),
                    &again,
                    placing,
                    &mut outcomes[n],
                );
                done += 1;
            }
        }
        let staged = areas.into_iter().map(|a| a.0);
        for staging in staged.chain(again.into_iter().map(|a| a.staging)) {
            // What cannot be removed now is removed by `clean_up` later.
            let _ = staging.remove();
        }
        Ok(canceled)
    }

    /// Puts one staged item in place, from the first extract or, where its name was taken there, from its own.
    fn one(
        &self,
        item: &Item,
        first: (&Path, &[NotExtracted]),
        again: &[&Again],
        placing: &mut Placing,
        outcomes: &mut Vec<Outcome>,
    ) {
        let own = again.iter().find(|a| a.path == item.path);
        let own_files = own.map(|a| a.staging.files());
        let (files, failures) = match own {
            Some(a) => (own_files.as_deref().unwrap_or(first.0), &a.failed[..]),
            None => first,
        };
        let below: Vec<&&Again> = again.iter().filter(|a| a.path != item.path).collect();

        // What could not be extracted is said, and what is left of it is taken out before anything moves.
        for f in failures {
            let why = || Failure::Extract(f.why.clone());
            if item.path == f.path {
                let whole_folder =
                    f.left && staged(files, &f.path).is_some_and(|(_, at)| at.is_dir());
                outcomes.push(failed(item, why()));
                if whole_folder {
                    // Only its permissions or times are missing; what is in it is whole.
                    continue;
                }
                return;
            }
            if item.path.is_in(&f.path) {
                // A folder above that is there without its permissions does no harm.
                if f.left {
                    continue;
                }
                outcomes.push(failed(item, why()));
                return;
            }
            if f.path.is_in(&item.path) && !below.iter().any(|a| f.path.is_in(&a.path)) {
                let mut result = failed(item, why());
                result.dest = item.dest.join(under(&f.path, &item.path));
                result.path = f.path.clone();
                outcomes.push(result);
                if f.left
                    && let Err(e) = remove_left(files, &f.path)
                {
                    outcomes.push(failed(item, io_failure(e)));
                    return;
                }
            }
        }
        let Some((_dir, from)) = staged(files, &item.path) else {
            outcomes.push(failed(item, Failure::Missing));
            return;
        };
        let mut result = outcome(item, Done::Restored);
        let taken = own.is_some_and(|a| a.taken);
        match self.place(item, &from, taken, placing, &mut result) {
            // Its folder was spelled otherwise.
            Ok(()) if own.is_some() => result.done = Done::Renamed,
            Ok(()) => {}
            Err(_) if placing.cancel.is_canceled() => result.done = Done::NotDone,
            Err(why) => result.done = Done::Failed(why),
        }
        let placed = matches!(result.done, Done::Restored | Done::Renamed);
        let folder = result.dest.clone();
        outcomes.push(result);
        if !placed {
            return;
        }
        for second in &below {
            outcomes.push(add_beside(item, &folder, second, placing));
        }
        if !below.is_empty()
            && let Ok(stamp) = Stamp::of(&folder)
        {
            // The folder is as this restore left it, with what was added.
            let _ = placing.journal.add(Line::Placed(bytes(&folder), stamp));
        }
    }

    fn place(
        &self,
        item: &Item,
        from: &Path,
        taken: bool,
        placing: &mut Placing,
        result: &mut Outcome,
    ) -> std::result::Result<(), Failure> {
        strip_set_id(from).map_err(io_failure)?;
        let dir = folder_for(item, &mut placing.journal, &mut placing.made)?;
        let name = item
            .dest
            .file_name()
            .ok_or(Failure::Blocked(Blocked::BadName))?;

        // A disk mounted inside the target: the copy on that disk takes the staged one's place.
        let mut other = None;
        let mut from = from.to_path_buf();
        let staged_on = fs::symlink_metadata(&from).map_err(io_failure)?.dev();
        if staged_on != dir.device().map_err(io_failure)? {
            let area =
                Staging::create(&self.state, &item.dest.with_file_name("")).map_err(io_failure)?;
            let to = area.files().join(name);
            let copied =
                copy_tree(&from, &to, placing.cancel).and_then(|()| sync_filesystem(&area.files()));
            from = to;
            other = Some(area);
            if let Err(e) = copied {
                if let Some(area) = other {
                    let _ = area.remove();
                }
                return Err(io_failure(e));
            }
        }

        let moved = self.move_in(item, &from, &dir, name, taken, placing, result);
        if let Some(area) = other {
            let _ = area.remove();
        }
        moved
    }

    #[allow(clippy::too_many_arguments)]
    fn move_in(
        &self,
        item: &Item,
        from: &Path,
        dir: &Dir,
        name: &OsStr,
        taken: bool,
        placing: &mut Placing,
        result: &mut Outcome,
    ) -> std::result::Result<(), Failure> {
        let there = dir.stat(name).map_err(io_failure)?;
        let label = placing.label;
        let folder = item.kind == Kind::Folder;
        let put = |placing: &mut Placing, new: &OsStr| {
            put_noted(placing, from, &dir.at(new), &item.dest.with_file_name(new))
        };
        let changed = |e: io::Error| match e.kind() {
            io::ErrorKind::AlreadyExists => Failure::Changed,
            _ => io_failure(e),
        };
        let beside = |placing: &mut Placing, result: &mut Outcome| {
            let new = under_new_name(name, label, folder, |new| put(placing, new))?;
            result.dest = item.dest.with_file_name(new);
            Ok(())
        };
        if taken {
            return beside(placing, result);
        }
        match (&item.conflict, item.choice) {
            (Some(_), Choice::KeepBoth) => beside(placing, result),
            (Some(conflict), Choice::Replace) if there.is_some() => {
                let is_folder = there.as_ref().is_some_and(|m| m.is_dir());
                if is_folder != (conflict.kind == Kind::Folder) {
                    return Err(Failure::Changed);
                }
                let old = there.as_ref().map_or(0, |m| m.ino());
                // What this run has just put there is not what the choice was about.
                if placing.ours.contains(&old) {
                    beside(placing, result)?;
                    result.done = Done::Renamed;
                    return Ok(());
                }
                if placing.in_parts && !is_folder && same_contents(from, &dir.at(name)) {
                    result.done = Done::Skipped;
                    return Ok(());
                }
                let original = bytes(&item.dest);
                let current = dir.at(name);
                let mut said = None;
                let trashed = self.trash.put(&current, &item.dest, &mut |to| {
                    // Asked again when the name in the Trash was taken meanwhile.
                    if let Some(taken) = said.take() {
                        placing.journal.add(Line::NotDone(taken))?;
                    }
                    placing.journal.add(Line::AboutTrash {
                        from: original.clone(),
                        to: bytes(to),
                        ino: old,
                        stamp: Stamp::of(&current)?,
                        disk: file_system(current.parent().unwrap_or(&current))?,
                    })?;
                    said = Some(bytes(to));
                    Ok(())
                });
                let trashed = match trashed {
                    Ok(trashed) => trashed,
                    Err(e) => {
                        if let Some(to) = said {
                            let _ = placing.journal.add(Line::NotDone(to));
                        }
                        return Err(Failure::NoTrash(e.to_string()));
                    }
                };
                let placed = placing
                    .journal
                    .add(Line::Trashed(original.clone(), bytes(&trashed)))
                    .and_then(|()| put(placing, name))
                    .map_err(changed);
                match placed {
                    Ok(()) => {
                        result.trashed = Some(trashed);
                        Ok(())
                    }
                    Err(why) => {
                        // Back where it was; if that fails too, the outcome says where it is.
                        if self.trash.take_back(&trashed, &dir.at(name)).is_err() {
                            result.trashed = Some(trashed);
                        } else {
                            let _ = placing.journal.add(Line::TookBack(bytes(&trashed)));
                        }
                        Err(why)
                    }
                }
            }
            _ => match put(placing, name) {
                // Another item of this run, under a name the disk takes for this one.
                Err(e)
                    if e.kind() == io::ErrorKind::AlreadyExists
                        && dir
                            .stat(name)
                            .map_err(io_failure)?
                            .is_some_and(|m| placing.ours.contains(&m.ino())) =>
                {
                    beside(placing, result)?;
                    result.done = Done::Renamed;
                    Ok(())
                }
                other => other.map_err(changed),
            },
        }
    }
}

/// Puts what a second extract got into the folder just placed, under a new name.
fn add_beside(item: &Item, folder: &Path, second: &Again, placing: &mut Placing) -> Outcome {
    let mut result = failed(item, Failure::Missing);
    let inside = under(&second.path, &item.path);
    result.path = second.path.clone();
    result.dest = folder.join(&inside);
    let files = second.staging.files();
    for f in &second.failed {
        if f.path == second.path && !(f.left && f.path.is_in(&item.path)) {
            result.done = Done::Failed(Failure::Extract(f.why.clone()));
            return result;
        }
        if f.left {
            let _ = remove_left(&files, &f.path);
        }
    }
    let Some((_dir, from)) = staged(&files, &second.path) else {
        return result;
    };
    let added = (|| {
        strip_set_id(&from).map_err(io_failure)?;
        let name = second.path.name();
        let mut dir = Dir::open(folder).map_err(io_failure)?;
        for part in inside.parent().into_iter().flat_map(Path::components) {
            dir = dir.child(part.as_os_str()).map_err(io_failure)?;
        }
        // The folder may have come without write permission; it gets it back.
        let mode = fs::metadata(dir.path()).map_err(io_failure)?.mode() & 0o7777;
        let open = |mode| fs::set_permissions(dir.path(), fs::Permissions::from_mode(mode));
        open(mode | 0o700).map_err(io_failure)?;
        let kind_is_folder = fs::symlink_metadata(&from).map_err(io_failure)?.is_dir();
        let dest = result.dest.clone();
        let new = under_new_name(
            OsStr::from_bytes(name),
            placing.label,
            kind_is_folder,
            |new| put_noted(placing, &from, &dir.at(new), &dest.with_file_name(new)),
        );
        open(mode).map_err(io_failure)?;
        new
    })();
    match added {
        Ok(new) => {
            result.dest.set_file_name(new);
            result.done = Done::Renamed;
        }
        Err(why) => result.done = Done::Failed(why),
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fsat::seen;
    use crate::{Conflict, Newer};
    use backups_core::Time;

    struct Writes;

    impl Extract for Writes {
        fn extract(
            &self,
            _: ArchiveId,
            _: &[BackupPath],
            staging: &Path,
            _: &Cancel,
            _: &mut dyn FnMut(ExtractProgress),
        ) -> Result<Extracted> {
            fs::write(staging.join("doc"), "from the backup")?;
            Ok(Extracted::default())
        }
    }

    /// A plan that replaces the file `doc` in `dir`.
    fn replace(dir: &Path) -> Plan {
        let dest = dir.join("doc");
        fs::write(&dest, "current").unwrap();
        Plan {
            archive: ArchiveId([0; 32]),
            free: u64::MAX,
            label: "then".into(),
            in_parts: false,
            key: Vec::new(),
            goes_on: false,
            items: vec![Item {
                path: BackupPath::from("doc"),
                kind: Kind::File,
                size: 15,
                files: 1,
                mtime: None,
                new_name: dest.clone(),
                dest,
                conflict: Some(Conflict {
                    kind: Kind::File,
                    size: 7,
                    mtime: Time(0),
                    newer: Newer::Current,
                    same: false,
                }),
                blocked: None,
                choice: Choice::Replace,
                base: dir.to_path_buf(),
                folder_modes: Vec::new(),
            }],
        }
    }

    #[test]
    fn everything_is_on_the_disk_before_what_depends_on_it() {
        let dir = tempfile::tempdir().unwrap();
        let base = fs::canonicalize(dir.path()).unwrap();
        let restorer = Restorer::new(&AppDirs::below(&base.join("app")), base.join("data"));
        let plan = replace(&base);
        seen::take();
        let report = restorer
            .run(&Writes, &plan, &Cancel::new(), &mut |_| {})
            .unwrap();
        assert_eq!(report.outcomes[0].done, Done::Restored);
        assert_eq!(
            seen::take(),
            [
                // Extracted, and on the disk before anything moves.
                "sync disk",
                // The Trash: its folder, then the note about the file, then the journal, then the move.
                "sync folder",
                "sync trashinfo",
                "sync folder",
                "sync folder",
                "journal AboutTrash",
                "sync journal",
                "move doc",
                "sync folder",
                "sync folder",
                "journal Trashed",
                "sync journal",
                "journal AboutPlace",
                "sync journal",
                "move doc",
                "sync folder",
                "sync folder",
                "journal Placed",
                "sync journal",
            ]
        );
    }
}
