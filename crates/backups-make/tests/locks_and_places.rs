//! Locks of others and of our own, and places that need care, on real borg.
#![allow(clippy::disallowed_methods)]

mod throwaway;

use std::fs;
use std::time::Duration;

use backups_core::{Error, RepositoryId, Stop, WriteEvent};
use backups_make::Engine;
use throwaway::*;

/// A borg that holds the repository's lock, in a process space of its own as in a container, with a number that nobody
/// has out here.
struct Contained(std::process::Child);

impl Contained {
    fn start(w: &World) -> Contained {
        let held = w.temp.path().join("held");
        let number = (700..9999)
            .find(|n| !std::path::Path::new(&format!("/proc/{n}")).exists())
            .unwrap();
        let script = format!(
            "echo {} > /proc/sys/kernel/ns_last_pid; borg with-lock {} sh -c 'touch {}; sleep 60'",
            number - 1,
            w.repo().display(),
            held.display(),
        );
        let child = w
            .fixture
            .command("unshare")
            .args(["-Urpf", "--kill-child", "--mount-proc", "sh", "-c", &script])
            .spawn()
            .unwrap();
        let contained = Contained(child);
        let start = std::time::Instant::now();
        while !held.exists() {
            assert!(start.elapsed() < Duration::from_secs(20), "no lock");
            std::thread::sleep(Duration::from_millis(20));
        }
        contained
    }
}

impl Drop for Contained {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn lock_files(w: &World) -> Vec<std::path::PathBuf> {
    fs::read_dir(w.repo().join("lock.exclusive"))
        .into_iter()
        .flatten()
        .map(|f| f.unwrap().path())
        .collect()
}

#[test]
fn the_lock_of_a_backup_in_a_container_is_not_broken() {
    let w = World::new();
    w.write("a", b"alpha");
    let mut borg = w.ready();
    let id = borg.prepare(&w.job(None), false, &Stop::new()).unwrap().id;
    let contained = Contained::start(&w);
    let lock = lock_files(&w);
    assert_eq!(lock.len(), 1);
    let mut borg = w.borg().with_patience(Duration::from_secs(2));
    let said = borg.prepare(&w.job(Some(&id)), false, &Stop::new());
    assert!(matches!(said, Err(Error::LockUnseen)), "{said:?}");
    assert_eq!(lock_files(&w), lock);

    // A stop ends the wait.
    let stop = Stop::new();
    let mut borg = w.borg();
    let start = std::time::Instant::now();
    std::thread::scope(|s| {
        s.spawn(|| {
            std::thread::sleep(Duration::from_millis(500));
            stop.stop(Duration::from_secs(60));
        });
        let said = borg.prepare(&w.job(Some(&id)), false, &stop);
        assert!(matches!(said, Err(Error::Canceled)), "{said:?}");
    });
    assert!(start.elapsed() < Duration::from_secs(5));
    assert_eq!(lock_files(&w), lock);

    // Its lock stays when it is killed, and nobody can tell that from one at work.
    drop(contained);
    assert_eq!(lock_files(&w), lock);
    let mut borg = w.borg().with_patience(Duration::from_secs(1));
    let said = borg.prepare(&w.job(Some(&id)), false, &Stop::new());
    assert!(matches!(said, Err(Error::LockUnseen)), "{said:?}");
    // Once the computer was started again it is surely left over.
    let file = fs::File::open(&lock[0]).unwrap();
    file.set_modified(std::time::UNIX_EPOCH + Duration::from_secs(1_000_000_000))
        .unwrap();
    borg.prepare(&w.job(Some(&id)), false, &Stop::new())
        .unwrap();
    assert!(lock_files(&w).is_empty());
}

#[test]
fn a_lock_that_our_own_borg_left_does_not_stay() {
    let w = World::new();
    w.write("big", &noise(60 << 20, 6));
    let mut borg = w.ready();
    let id = borg.prepare(&w.job(None), false, &Stop::new()).unwrap().id;
    let mut new = w.new_archive(NAME);
    new.compression = "zlib,9".into();
    let mut lock = Vec::new();
    let said = borg.create(&new, &Stop::new(), &mut |e| {
        if matches!(e, WriteEvent::Progress { bytes, .. } if bytes > 8 << 20) && lock.is_empty() {
            lock = lock_files(&w);
            let name = lock[0].file_name().unwrap().to_str().unwrap().to_string();
            let number = name.rsplit_once('-').unwrap().0.rsplit_once('.').unwrap().1;
            // SAFETY: the borg that this test started.
            unsafe { libc::kill(number.parse().unwrap(), libc::SIGKILL) };
        }
    });
    assert!(
        matches!(said, Err(Error::Borg { code: None, .. })),
        "{said:?}"
    );
    assert_eq!(lock_files(&w), lock, "the test needs a lock that is left");
    // Another run of the program, which knows it from the note alone.
    let mut borg = w.borg().with_patience(Duration::from_secs(1));
    borg.prepare(&w.job(Some(&id)), false, &Stop::new())
        .unwrap();
    borg.create(&w.new_archive(LATER), &Stop::new(), &mut |_| {})
        .unwrap();
}

/// Its passphrase is not ours, so borg could only say that ours is wrong.
#[test]
fn another_repository_with_another_passphrase_is_told_as_not_ours() {
    let w = World::new();
    let known = RepositoryId("00".repeat(32));
    let theirs = w
        .borg_with_passphrase("another")
        .prepare(&w.job(None), false, &Stop::new())
        .unwrap()
        .id;
    let before = w.repository_files();
    let mut borg = w.borg();
    let said = borg.prepare(&w.job(Some(&known)), true, &Stop::new());
    assert_eq!(said.unwrap().id, theirs);
    assert!(borg.compact(&Stop::new()).is_err());
    assert!(before == w.repository_files(), "it was written to");
}

#[test]
fn a_plain_folder_is_not_made_on_another_file_system() {
    let mut w = World::new();
    let mount = w.temp.path().join("nas");
    let folder = mount.join("backups");
    fs::create_dir(&mount).unwrap();
    w.at(&folder);
    w.chosen_on("the-nas");
    let point = mount.to_str().unwrap();
    let mut borg = w.borg().with_mounts(mounts(&[("/", "the-computer")]));
    let said = borg.prepare(&w.job(None), false, &Stop::new());
    assert!(matches!(said, Err(Error::NotThere)), "{said:?}");
    assert!(!folder.exists());
    let there = mounts(&[("/", "the-computer"), (point, "the-nas")]);
    let mut borg = w.borg().with_mounts(there);
    borg.prepare(&w.job(None), false, &Stop::new()).unwrap();
    assert!(folder.join("config").is_file());
}
