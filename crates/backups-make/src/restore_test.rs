//! The restore test: a few files of the newest backup are extracted and compared with the ones on the disk.

use std::collections::hash_map::RandomState;
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::hash::{BuildHasher, Hasher};
use std::io::{self, Read};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{DirBuilderExt, MetadataExt};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use backups_core::{
    AppDirs, ArchiveId, ArchiveInfo, ArchiveState, BackupPath, Cancel, Entry, Error, Index, Kind,
    Location, PassphraseSource, Result, Session, Stop, Time,
};
use backups_plan::Tested;

/// How many files are tested, and how large they may be together.
const FILES: usize = 20;
const BYTES: u64 = 50 * 1000 * 1000;
/// What counts as changed lately: half of the files are taken from these.
const LATELY: i64 = 7 * 24 * 3600 * 1_000_000_000;
/// How many files are drawn from the backup to find enough that are still the same on the disk.
const DRAWN: usize = 400;

/// The folder the files are extracted into, below the app's cache.
const STAGING: &str = "restore-test";

pub(crate) fn restore_test(
    dirs: &AppDirs,
    location: Location,
    secrets: Arc<dyn PassphraseSource>,
    env: Vec<(OsString, OsString)>,
    archive: &ArchiveInfo,
    again: &[BackupPath],
    stop: &Stop,
) -> Result<Tested> {
    let session = Session::with_env(dirs.clone(), location.clone(), secrets, env);
    session.allow_ssh();
    let staging = dirs.cache.join(STAGING);
    let cancel = Cancel::new();
    let done = AtomicBool::new(false);
    std::thread::scope(|scope| {
        scope.spawn(|| {
            while !done.load(Ordering::Relaxed) {
                if stop.asked().is_some() {
                    cancel.cancel();
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
        let tested = test(dirs, &location, &session, archive, again, &staging, &cancel);
        done.store(true, Ordering::Relaxed);
        // What a run that was killed left goes the next time.
        let _ = fs::remove_dir_all(&staging);
        tested
    })
}

fn test(
    dirs: &AppDirs,
    location: &Location,
    session: &Session,
    archive: &ArchiveInfo,
    again: &[BackupPath],
    staging: &Path,
    cancel: &Cancel,
) -> Result<Tested> {
    // Borg's modules are used only with the versions they were tried with. The plain command reads for the others.
    match session.check(cancel) {
        Err(Error::ModulesUnusable { why, .. }) => session.use_command(&why)?,
        other => drop(other?),
    }
    let index = indexed(dirs, location, session, archive.id, cancel)?;
    let chosen = choose(&index, archive, again, cancel)?;
    let mut tested = Tested {
        time: now(),
        files: chosen.len() as u32,
        differ: 0,
        names: Vec::new(),
    };
    if chosen.is_empty() {
        return Ok(tested);
    }
    match fs::remove_dir_all(staging) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e.into()),
        _ => {}
    }
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(staging)?;
    let paths: Vec<BackupPath> = chosen.iter().map(|e| e.path.clone()).collect();
    session.extract(archive.id, &paths, staging, cancel, &mut |_| {})?;
    for entry in &chosen {
        if cancel.is_canceled() {
            return Err(Error::Canceled);
        }
        let got = staging.join(OsStr::from_bytes(entry.path.as_bytes()));
        let live = on_disk(&entry.path);
        if same_contents(&got, &live).unwrap_or(false) {
            continue;
        }
        // A file that changed while the test ran says nothing about the backup.
        if !unchanged(entry) {
            tested.files -= 1;
        } else if !same_contents(&got, &live).unwrap_or(false) {
            tested.differ += 1;
            tested.names.push(entry.path.clone());
        }
    }
    Ok(tested)
}

/// The index, once it holds the archive.
fn indexed(
    dirs: &AppDirs,
    location: &Location,
    session: &Session,
    archive: ArchiveId,
    cancel: &Cancel,
) -> Result<Index> {
    let ready = || {
        let index = Index::open(dirs, location).ok()?;
        let state = index.archive(archive).ok()?.state;
        (state == ArchiveState::Ready).then_some(index)
    };
    loop {
        if let Some(index) = ready() {
            return Ok(index);
        }
        if session.update(Some(1), cancel, &mut |_| {})?.indexed == 0 {
            return ready().ok_or(Error::NoSuchArchive(archive));
        }
    }
}

/// Files whose size and time on the disk are those of the backup, first those
/// `again`, then others chosen at random, half of them lately changed.
fn choose(
    index: &Index,
    archive: &ArchiveInfo,
    again: &[BackupPath],
    cancel: &Cancel,
) -> Result<Vec<Entry>> {
    let mut random = Random::new();
    let mut lately = Drawn::default();
    let mut older = Drawn::default();
    let mut folders = vec![BackupPath::root()];
    while let Some(folder) = folders.pop() {
        if cancel.is_canceled() {
            return Err(Error::Canceled);
        }
        for entry in index.list(archive.id, &folder)? {
            match (entry.kind, entry.mtime) {
                (Kind::Folder, _) => folders.push(entry.path),
                (Kind::File, Some(mtime)) if entry.size <= BYTES => {
                    let drawn = if mtime.0 > archive.time.0 - LATELY {
                        &mut lately
                    } else {
                        &mut older
                    };
                    drawn.offer(entry, &mut random);
                }
                _ => {}
            }
        }
    }
    let mut same = |drawn: Drawn| {
        let mut all: Vec<Entry> = drawn.kept.into_iter().filter(unchanged).collect();
        random.shuffle(&mut all);
        all
    };
    let mut lately = same(lately).into_iter();
    let older = same(older).into_iter();
    let half: Vec<Entry> = lately.by_ref().take(FILES / 2).collect();
    let again = again.iter().filter_map(|p| index.entry(archive.id, p).ok());
    let again = again.filter(|e| e.kind == Kind::File && unchanged(e));
    let mut chosen: Vec<Entry> = Vec::new();
    let mut bytes = 0;
    for entry in again.chain(half).chain(older).chain(lately) {
        let is_new = chosen.iter().all(|c| c.path != entry.path);
        if is_new && chosen.len() < FILES && bytes + entry.size <= BYTES {
            bytes += entry.size;
            chosen.push(entry);
        }
    }
    Ok(chosen)
}

/// Where a path of our archives is on the disk: they are made from absolute folders.
pub(crate) fn on_disk(path: &BackupPath) -> PathBuf {
    Path::new("/").join(OsStr::from_bytes(path.as_bytes()))
}

fn unchanged(entry: &Entry) -> bool {
    fs::symlink_metadata(on_disk(&entry.path)).is_ok_and(|disk| {
        let micros = disk.mtime() * 1_000_000 + disk.mtime_nsec() / 1000;
        disk.is_file()
            && disk.len() == entry.size
            // The plain borg command rounds to the nearest microsecond, so it can tell the next one.
            && entry.mtime.is_some_and(|t| (0..=1).contains(&(t.micros() - micros)))
    })
}

fn same_contents(one: &Path, two: &Path) -> io::Result<bool> {
    let (mut one, mut two) = (File::open(one)?, File::open(two)?);
    let (mut a, mut b) = (vec![0; 1 << 16], vec![0; 1 << 16]);
    loop {
        let n = one.read(&mut a)?;
        if n == 0 {
            return Ok(two.read(&mut b)? == 0);
        }
        match two.read_exact(&mut b[..n]) {
            Ok(()) if a[..n] == b[..n] => {}
            Ok(()) => return Ok(false),
            Err(e) if e.kind() == io::ErrorKind::UnexpectedEof => return Ok(false),
            Err(e) => return Err(e),
        }
    }
}

fn now() -> Time {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    Time(now.as_nanos() as i64)
}

/// A sample in which every file offered has the same chance to be.
#[derive(Default)]
struct Drawn {
    seen: u64,
    kept: Vec<Entry>,
}

impl Drawn {
    fn offer(&mut self, entry: Entry, random: &mut Random) {
        self.seen += 1;
        if self.kept.len() < DRAWN {
            self.kept.push(entry);
        } else if let Some(place) = self.kept.get_mut(random.below(self.seen) as usize) {
            *place = entry;
        }
    }
}

/// Numbers that differ from run to run. Good enough to choose files by.
struct Random(u64);

impl Random {
    fn new() -> Random {
        Random(RandomState::new().build_hasher().finish() | 1)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 % n.max(1)
    }

    fn shuffle<T>(&mut self, all: &mut [T]) {
        for i in (1..all.len()).rev() {
            all.swap(i, self.below(i as u64 + 1) as usize);
        }
    }
}
