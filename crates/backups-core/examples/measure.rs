//! Times what the window asks of an index, and reading single files. Prints numbers only, no names.
//!
//! `measure DATA-FOLDER PLACE [FOLDER INTO]`, with the passphrase on standard input. The index must be there.
//! Extracts FOLDER of the newest backup into INTO, which must be empty.

use std::fs::File;
use std::io::sink;
use std::os::fd::AsFd;
use std::sync::Arc;
use std::time::{Duration, Instant};

use backups_core::{
    AppDirs, ArchiveState, BackupPath, Cancel, Entry, FromFd, Index, Kind, Location, Search,
    Session,
};

/// Runs `f` once and then nine more times.
fn time<T>(what: &str, mut f: impl FnMut() -> T) -> T {
    let start = Instant::now();
    let mut out = f();
    let first = start.elapsed();
    let mut rest: Vec<Duration> = Vec::new();
    for _ in 0..9 {
        let start = Instant::now();
        out = f();
        rest.push(start.elapsed());
    }
    rest.sort();
    println!(
        "{what}: first {:.1} ms, then {:.1} ms",
        ms(first),
        ms(rest[4])
    );
    out
}

fn ms(d: Duration) -> f64 {
    d.as_secs_f64() * 1000.0
}

struct Dice(u64);

impl Dice {
    fn roll(&mut self, sides: usize) -> usize {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0 as usize % sides
    }
}

fn main() {
    let words: Vec<String> = std::env::args().skip(1).collect();
    let dirs = AppDirs::below(words[0].as_ref());
    let mut location = Location::new(words[1].as_str());
    location.ssh_command = std::env::var("MEASURE_SSH").ok();
    let index = time("open the index", || Index::open(&dirs, &location).unwrap());
    let (names, size) = index.size().unwrap();
    let series = time("series", || index.series().unwrap())[0].id;
    let archives = time("archives", || index.archives(series).unwrap());
    let ready: Vec<_> = archives
        .iter()
        .filter(|a| a.state == ArchiveState::Ready)
        .collect();
    println!(
        "{} backups, {names} names, {} MB",
        ready.len(),
        size / 1_000_000
    );
    let (newest, oldest) = (ready[0].id, ready[ready.len() - 1].id);

    // Folders found by going down at random, and the largest one seen.
    let mut dice = Dice(1234567);
    let mut folders: Vec<BackupPath> = vec![BackupPath::root()];
    let mut files: Vec<Entry> = Vec::new();
    let mut largest = (0, BackupPath::root());
    let mut listing: Vec<Duration> = Vec::new();
    for _ in 0..300 {
        let mut at = BackupPath::root();
        loop {
            let start = Instant::now();
            let entries = index.list(newest, &at).unwrap();
            listing.push(start.elapsed());
            if entries.len() > largest.0 {
                largest = (entries.len(), at.clone());
            }
            files.extend(
                entries
                    .iter()
                    .filter(|e| e.kind == Kind::File)
                    .nth(dice.roll(9))
                    .cloned(),
            );
            let inside: Vec<&Entry> = entries.iter().filter(|e| e.kind == Kind::Folder).collect();
            if inside.is_empty() {
                break;
            }
            at = inside[dice.roll(inside.len())].path.clone();
            folders.push(at.clone());
        }
    }
    listing.sort();
    let slowest = listing[listing.len() - 1];
    println!(
        "list {} folders: middle {:.2} ms, slowest {:.1} ms",
        listing.len(),
        ms(listing[listing.len() / 2]),
        ms(slowest)
    );
    let largest = &largest.1;
    let n = time("list the largest folder, newest", || {
        index.list(newest, largest).unwrap().len()
    });
    println!("  {n} entries");
    time("list the same folder, oldest", || {
        index.list(oldest, largest).map(|l| l.len()).unwrap_or(0)
    });
    time("list the top", || {
        index.list(newest, &BackupPath::root()).unwrap()
    });
    time("timeline of the top", || {
        index.marks(series, &BackupPath::root()).unwrap()
    });
    time("timeline of a folder", || {
        index.marks(series, largest).unwrap()
    });
    let file = &files[files.len() / 2].path;
    time("versions of a file", || {
        index.versions(series, file).unwrap()
    });
    time("life of a file", || index.life(series, file).unwrap());
    for text in ["report", "zzz", "main utils", "7", "jpg"] {
        let search = Search {
            text: text.into(),
            series,
            folder: BackupPath::root(),
            limit: 200,
        };
        let found = time(&format!("find `{text}`"), || index.search(&search).unwrap());
        println!("  {} found, more: {}", found.found.len(), found.more);
    }

    if words.len() < 4 {
        return;
    }
    let input: File = std::io::stdin()
        .as_fd()
        .try_clone_to_owned()
        .unwrap()
        .into();
    let session = Session::new(dirs, location, Arc::new(FromFd::new(input.into())));
    session.allow_ssh();
    let cancel = Cancel::new();
    let read = |e: &Entry, archive| {
        let start = Instant::now();
        session
            .read_file(archive, &e.path, None, &mut sink(), &cancel)
            .unwrap();
        start.elapsed()
    };
    println!(
        "first file, with starting the reader: {:.0} ms",
        ms(read(&files[0], newest))
    );
    let mut at_once: Vec<Duration> = (0..40)
        .map(|_| read(&files[dice.roll(files.len())], newest))
        .collect();
    // As a person would: with a pause, in which the lock is let go.
    let mut paused: Vec<Duration> = Vec::new();
    for _ in 0..12 {
        std::thread::sleep(Duration::from_millis(1500));
        paused.push(read(&files[dice.roll(files.len())], newest));
    }
    for (what, all) in [
        ("one after the other", &mut at_once),
        ("after a pause", &mut paused),
    ] {
        all.sort();
        println!(
            "small files {what}: middle {:.0} ms, slowest {:.0} ms",
            ms(all[all.len() / 2]),
            ms(all[all.len() - 1])
        );
    }
    let start = Instant::now();
    let folder = BackupPath::from(words[2].as_str());
    let done = session
        .extract(newest, &[folder], words[3].as_ref(), &cancel, &mut |_| {})
        .unwrap();
    println!(
        "extract: {} files, {} bytes, {} failed, {:.1} s",
        done.files,
        done.bytes,
        done.failed.len(),
        start.elapsed().as_secs_f64()
    );
    println!("longest lock: {} ms", session.longest_hold().as_millis());
}
