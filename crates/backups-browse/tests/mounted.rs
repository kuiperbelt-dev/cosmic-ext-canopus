//! The mounted file system, compared with what `borg extract` gives. Needs borg, /dev/fuse and fusermount3.

#[path = "../../backups-core/tests/common/mod.rs"]
mod common;
mod support;

use std::ffi::CString;
use std::fs::{self, File};
use std::io::{ErrorKind, Read, Seek, SeekFrom};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::FileExt;
use std::path::{Path, PathBuf};

use std::sync::atomic::{AtomicBool, Ordering};

use std::time::{Duration, Instant};

use backups_browse::Ended;
use backups_fixture::ARCHIVES;
use common::{OnDisk, archives, walk, world};
use support::*;

/// The plain command tells nothing about extended attributes.
fn without_note(mut there: OnDisk) -> OnDisk {
    there.note = None;
    there
}

#[test]
fn every_backup_is_as_borg_extracts_it() {
    let w = world();
    let (session, _) = w.ready();
    let m = Mounted::new(&w, session, LONG);
    let backups = m.backups();
    assert_eq!(backups.len(), ARCHIVES.len());
    for (folder, (name, _)) in backups.iter().zip(ARCHIVES) {
        let into = w.temp.path().join("extracted").join(name);
        w.borg_extract(name, &into);
        // The folders that are only the way to what was chosen are left out: here `home`.
        let theirs = walk(&into.join("home"));
        let ours = walk(folder);
        let names =
            |m: &std::collections::BTreeMap<Vec<u8>, OnDisk>| m.keys().cloned().collect::<Vec<_>>();
        assert_eq!(names(&ours), names(&theirs), "{name}");
        assert!(ours.len() > 300);
        for (path, there) in theirs {
            let path_text = String::from_utf8_lossy(&path).into_owned();
            assert!(ours[&path] == there, "{name}: {path_text}");
        }
    }
}

#[test]
fn a_large_file_reads_the_same_from_anywhere_by_many() {
    let w = world();
    let big = random(7, 30_000_000);
    w.fixture.write("home/ada/big.bin", &big, 1_800_000_000);
    fs::hard_link(
        w.fixture.live().join("home/ada/big.bin"),
        w.fixture.live().join("home/ada/same.bin"),
    )
    .unwrap();
    w.fixture
        .backup("tern-home-2027-03-11T10:00:00", "2027-03-11T10:00:00");
    // One more, so that the entry of the file is read from a place that is not the newest.
    fs::remove_file(w.fixture.live().join("home/ada/big.bin")).unwrap();
    fs::remove_file(w.fixture.live().join("home/ada/same.bin")).unwrap();
    w.fixture
        .backup("tern-home-2027-03-11T11:00:00", "2027-03-11T11:00:00");
    let (session, _) = w.ready();
    let m = Mounted::new(&w, session, LONG);
    let folder = m.backups()[ARCHIVES.len()].join("ada");
    std::thread::scope(|s| {
        for n in 0..16u64 {
            let (big, folder) = (&big, &folder);
            s.spawn(move || {
                let name = if n % 2 == 0 { "big.bin" } else { "same.bin" };
                let mut file = File::open(folder.join(name)).unwrap();
                if n < 4 {
                    let mut all = Vec::new();
                    file.read_to_end(&mut all).unwrap();
                    assert!(all == *big);
                    return;
                }
                for place in random(n + 1, 8 * 40).as_chunks::<8>().0 {
                    let at = u64::from_le_bytes(*place) % (big.len() as u64 + 5000);
                    let mut part = vec![0; 100_000];
                    file.seek(SeekFrom::Start(at)).unwrap();
                    let got = file.read(&mut part).unwrap();
                    let from = (at as usize).min(big.len());
                    let to = (from + part.len()).min(big.len());
                    assert!(got > 0 || from == big.len());
                    assert!(part[..got] == big[from..to][..got], "at {at}");
                }
            });
        }
    });
}

#[test]
fn nothing_can_be_written() {
    let w = world();
    let (session, _) = w.ready();
    let m = Mounted::new(&w, session, LONG);
    let folder = m.backups()[0].join("ada");
    let refused = [
        File::create(folder.join("new")).unwrap_err(),
        fs::create_dir(folder.join("new")).unwrap_err(),
        fs::remove_dir_all(&folder).unwrap_err(),
        fs::rename(&folder, folder.with_file_name("x")).unwrap_err(),
    ];
    for e in refused {
        assert_eq!(e.kind(), ErrorKind::ReadOnlyFilesystem);
    }
}

struct Stops<'a>(&'a AtomicBool);

impl Drop for Stops<'_> {
    fn drop(&mut self) {
        self.0.store(true, Ordering::Relaxed);
    }
}

#[test]
fn a_backup_runs_while_a_file_is_open_and_read() {
    let w = world();
    w.fixture
        .write("home/ada/big.bin", &random(9, 60_000_000), 1_800_000_000);
    w.fixture
        .backup("tern-home-2027-03-11T10:00:00", "2027-03-11T10:00:00");
    let (session, index) = w.ready();
    let m = Mounted::new(&w, session, LONG);
    let path = m.backups()[ARCHIVES.len()].join("ada/big.bin");
    let before = m.backups().len();
    let stop = AtomicBool::new(false);
    std::thread::scope(|s| {
        // Also when a backup fails: the scope waits for the reader, for good.
        let _stops = Stops(&stop);
        s.spawn(|| {
            while !stop.load(Ordering::Relaxed) {
                let mut file = File::open(&path).unwrap();
                // What the kernel keeps would be read without us.
                unsafe { libc::posix_fadvise(file.as_raw_fd(), 0, 0, libc::POSIX_FADV_DONTNEED) };
                std::io::copy(&mut file, &mut std::io::sink()).unwrap();
            }
        });
        std::thread::sleep(Duration::from_millis(500));
        for n in 0..4 {
            // Borg waits for one second, as with any other program.
            w.fixture.backup(
                &format!("tern-home-2027-03-12T1{n}:00:00"),
                &format!("2027-03-12T1{n}:00:00"),
            );
        }
    });
    // They show, and deleted ones go, with no window that reads them.
    wait_for("the new backups", || m.backups().len() == before + 4);
    assert_eq!(archives(&index).len(), before + 4);
    let name = w.fixture.archive(ARCHIVES[0].0);
    w.fixture.run(&["delete", &name]);
    let oldest = m.backups()[0].clone();
    wait_for("the deleted one to go", || !m.backups().contains(&oldest));
    wait_for("its files to go", || {
        fs::metadata(oldest.join("ada")).is_err()
    });
}

#[test]
fn it_ends_when_the_disk_goes_while_a_file_is_open() {
    let w = world();
    w.fixture
        .write("home/ada/big.bin", &random(5, 40_000_000), 1_800_000_000);
    w.fixture
        .backup("tern-home-2027-03-11T10:00:00", "2027-03-11T10:00:00");
    let (session, _) = w.ready();
    let mut m = Mounted::new(&w, session, LONG);
    let path = m.backups()[ARCHIVES.len()].join("ada/big.bin");
    let file = File::open(&path).unwrap();
    let mut part = vec![0; 4096];
    file.read_exact_at(&mut part, 0).unwrap();
    fs::rename(w.fixture.repo(), w.temp.path().join("away")).unwrap();
    let start = Instant::now();
    // The reader may still have the repository open for a moment.
    let mut places = (1..10).map(|n| n * 4_000_000);
    while file
        .read_exact_at(&mut part, places.next().unwrap())
        .is_ok()
    {
        std::thread::sleep(Duration::from_millis(400));
    }
    assert!(start.elapsed() < Duration::from_secs(10), "it hangs");
    assert_eq!(m.end(), Ended::DiskGone);
    assert!(!is_mounted(&m.point));
    assert!(!m.point.exists());
}

#[test]
fn the_program_cleans_up_when_told_and_when_killed() {
    let mut w = world();
    // Where the program looks for the index.
    w.dirs.data = w.temp.path().join("xdg/cosmic-ext-canopus");
    w.ready();
    let (mut first, point) = program(&w, &w.location());
    let point = PathBuf::from(point);
    let file = walk_names(&point)
        .into_iter()
        .find(|p| fs::metadata(p).is_ok_and(|m| m.is_file() && m.len() > 0))
        .unwrap();
    assert!(!fs::read(&file).unwrap().is_empty());

    // A second one finds the first and ends.
    let (mut second, same) = program(&w, &w.location());
    assert_eq!(PathBuf::from(same), point);
    assert!(second.wait().unwrap().success());
    assert!(is_mounted(&point));

    first.kill().unwrap();
    first.wait().unwrap();

    // Also when the dead one is still there.
    let (mut third, again) = program(&w, &w.location());
    assert_eq!(PathBuf::from(again), point);
    let open = File::open(&file).unwrap();
    // SAFETY: a plain call on a process that was started here and not waited for.
    unsafe { libc::kill(third.id() as i32, libc::SIGTERM) };
    let start = Instant::now();
    assert!(third.wait().unwrap().success());
    assert!(start.elapsed() < Duration::from_secs(8));
    assert!(!is_mounted(&point));
    drop(open);
}

#[test]
fn without_borgs_modules_files_read_the_same() {
    let w = world();
    let big = random(3, 20_000_000);
    w.fixture.write("home/ada/big.bin", &big, 1_800_000_000);
    w.fixture
        .write("home/ada/first.txt", b"both names", 1_800_000_000);
    fs::hard_link(
        w.fixture.live().join("home/ada/first.txt"),
        w.fixture.live().join("home/ada/second.txt"),
    )
    .unwrap();
    w.fixture
        .backup("tern-home-2027-03-11T10:00:00", "2027-03-11T10:00:00");
    w.ready();
    let m = Mounted::new(&w, without_modules(&w), LONG);
    let folder = m.backups()[ARCHIVES.len()].join("ada");
    // One file at a time, asked for by several at once.
    std::thread::scope(|s| {
        for name in ["first.txt", "second.txt", "first.txt"] {
            let path = folder.join(name);
            s.spawn(move || assert_eq!(fs::read(path).unwrap(), b"both names"));
        }
    });
    let (name, _) = ARCHIVES[ARCHIVES.len() - 1];
    let into = w.temp.path().join("extracted");
    w.borg_extract(name, &into);
    // One folder of them, with names that are no text among them: each file starts borg, which takes a while.
    let theirs = walk(&into.join("home/ada/Documents"));
    let ours = walk(&m.backups()[ARCHIVES.len() - 1].join("ada/Documents"));
    for (path, there) in theirs {
        let text = String::from_utf8_lossy(&path).into_owned();
        assert!(ours[&path] == without_note(there), "{text}");
    }
    // More than is kept in memory is not read at all.
    let e = fs::read(folder.join("big.bin")).unwrap_err();
    assert_eq!(e.kind(), ErrorKind::FileTooLarge);
}

fn attribute_names(path: &Path) -> Vec<String> {
    let path = CString::new(path.as_os_str().as_bytes()).unwrap();
    let mut names = vec![0u8; 4096];
    // SAFETY: the name ends in NUL and the buffer has the length given.
    let n = unsafe { libc::listxattr(path.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
    assert!(n >= 0, "{}", std::io::Error::last_os_error());
    names.truncate(n as usize);
    let mut all: Vec<String> = names
        .split(|b| *b == 0)
        .filter(|n| !n.is_empty())
        .map(|n| String::from_utf8_lossy(n).into_owned())
        .collect();
    all.sort();
    all
}

/// An access list as the kernel writes it: user `rw-`, the user 65534 `r--`, group `r--`, mask `r--`, others none.
fn access_list() -> Vec<u8> {
    let mut list = 2u32.to_le_bytes().to_vec();
    let none = u32::MAX;
    for (tag, allowed, id) in [
        (0x01u16, 6u16, none),
        (0x02, 4, 65534),
        (0x04, 4, none),
        (0x10, 4, none),
        (0x20, 0, none),
    ] {
        list.extend(tag.to_le_bytes());
        list.extend(allowed.to_le_bytes());
        list.extend(id.to_le_bytes());
    }
    list
}

#[test]
fn attributes_and_access_lists_are_those_of_the_backup() {
    let w = world();
    w.fixture
        .write("home/ada/listed.txt", b"listed", 1_800_000_000);
    w.fixture
        .write("home/ada/plain.txt", b"plain", 1_800_000_000);
    let listed = w.fixture.live().join("home/ada/listed.txt");
    set_attribute(&listed, "user.comment", b"from the garden");
    set_attribute(&listed, "user.xdg.tags", b"a,b");
    set_attribute(&listed, "system.posix_acl_access", &access_list());
    w.fixture
        .backup("tern-home-2027-03-11T10:00:00", "2027-03-11T10:00:00");
    let (session, _) = w.ready();
    let m = Mounted::new(&w, session, LONG);
    let folder = m.backups()[ARCHIVES.len()].join("ada");
    let shown = folder.join("listed.txt");
    assert_eq!(
        attribute(&shown, "user.comment").unwrap(),
        b"from the garden"
    );
    assert_eq!(attribute(&shown, "user.xdg.tags").unwrap(), b"a,b");
    assert_eq!(
        attribute(&shown, "system.posix_acl_access").unwrap(),
        access_list()
    );
    let names = attribute_names(&shown);
    assert_eq!(
        names,
        ["system.posix_acl_access", "user.comment", "user.xdg.tags"]
    );
    assert!(attribute_names(&folder.join("plain.txt")).is_empty());
    let none = attribute(&folder.join("plain.txt"), "user.comment").unwrap_err();
    assert_eq!(none.raw_os_error(), Some(libc::ENODATA));
}
