mod common;

use std::collections::BTreeMap;
use std::ffi::CString;
use std::fs;
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use backups_import::*;
use common::*;

fn read_made(extra: &str) -> (Temp, Result<Imported, ImportError>) {
    let t = temp();
    database(&t.homes.data.join("Vorta"), extra);
    let sources = find(&t.homes);
    assert_eq!(sources.len(), 1);
    let read = read(&sources[0], &t.homes);
    (t, read)
}

#[test]
fn a_profile_comes_over() {
    let (t, imported) = read_made("");
    let imported = imported.unwrap();
    assert_eq!(imported.profiles.len(), 3);
    let home = &imported.profiles[0];
    assert_eq!(home.name, "Home");
    assert_eq!(home.repository_name, "On the NAS");
    assert_eq!(home.encrypted, Some(true));
    let location = home.location.as_ref().unwrap();
    assert_eq!(location.url, "ssh://ada@nas.example:2222/./borg");
    assert_eq!(location.ssh_key, Some(t.homes.home.join(".ssh/id_backup")));
    assert_eq!(
        location.remote_borg.as_deref(),
        Some("/usr/local/bin/borg1")
    );
    assert_eq!(location.ssh_command, None);
    assert_eq!(
        home.not_taken,
        [
            NotTaken::Argument("--upload-ratelimit=500".into()),
            NotTaken::Argument("--rsh".into()),
            NotTaken::Argument("ssh -v".into()),
            NotTaken::CommandBeforeBackup,
        ]
    );
    assert_eq!(
        home.folders,
        [
            PathBuf::from("/home/ada/Documents"),
            PathBuf::from("/home/ada/notes.txt")
        ]
    );
    assert_eq!(home.compression, "zstd,3");
    assert_eq!(imported.profiles[1].compression, "lz4");
    assert_eq!(home.archive_name, "{hostname}-home-{now:%Y}");
    assert_eq!(
        home.schedule,
        Schedule::Every {
            count: 3,
            unit: Unit::Hours
        }
    );
    assert_eq!(
        home.keep,
        Keep {
            remove_old: true,
            hourly: 2,
            daily: 7,
            weekly: 4,
            monthly: 6,
            yearly: 0,
            within: Some("10H".into()),
            prefix: "{hostname}-home-".into(),
        }
    );
}

#[test]
fn every_kind_of_exclusion_is_kept() {
    let (_t, imported) = read_made("");
    let e = &imported.unwrap().profiles[0].exclusions;
    let rule = |text: &str, enabled| Rule {
        text: text.into(),
        enabled,
    };
    assert_eq!(e.custom, [rule("*.bak", true), rule("*.old", false)]);
    assert_eq!(e.patterns, ["*.iso", "/home/ada/tmp"]);
    assert_eq!(
        e.if_present,
        [rule(".nobackup", true), rule("CACHEDIR.TAG", false)]
    );
    assert_eq!(e.presets.len(), 2);
    assert_eq!(e.presets[0].id, "python-cache");
    assert!(e.presets[0].name.is_some());
    assert!(
        e.presets[0]
            .patterns
            .iter()
            .any(|p| p.contains("__pycache__"))
    );
    assert_eq!(e.presets[1].id, "from-a-later-vorta");
    assert_eq!(e.presets[1].name, None);
    assert!(e.presets[1].patterns.is_empty());
}

#[test]
fn addresses_and_program_paths_that_could_mislead_are_refused() {
    let (_t, imported) = read_made(
        "UPDATE repomodel SET url = '-oProxyCommand=x' WHERE id = 2;
         UPDATE repomodel SET extra_borg_arguments = '--remote-path=\"borg;rm\"' WHERE id = 1;",
    );
    let profiles = imported.unwrap().profiles;
    assert_eq!(profiles[0].location.as_ref().unwrap().remote_borg, None);
    assert!(profiles[0].not_taken.contains(&NotTaken::RemotePath));
    assert_eq!(profiles[1].location, None);
    assert!(profiles[1].not_taken.contains(&NotTaken::Address));

    let (_t, imported) = read_made("UPDATE repomodel SET extra_borg_arguments = '\"open' ");
    assert!(
        imported.unwrap().profiles[0]
            .not_taken
            .contains(&NotTaken::Arguments)
    );
}

/// Every file of a folder with its contents.
fn contents(folder: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    fs::read_dir(folder)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| (p.clone(), fs::read(p).unwrap()))
        .collect()
}

/// Watches a folder for anything that could change it.
struct Watch(OwnedFd);

impl Watch {
    fn new(folder: &Path) -> Watch {
        // SAFETY: plain system calls; the descriptor is owned from here on.
        let fd = unsafe { libc::inotify_init1(libc::IN_NONBLOCK) };
        assert!(fd >= 0);
        let fd = unsafe { OwnedFd::from_raw_fd(fd) };
        let path = CString::new(folder.as_os_str().as_bytes()).unwrap();
        let mask = libc::IN_CLOSE_WRITE
            | libc::IN_MODIFY
            | libc::IN_ATTRIB
            | libc::IN_CREATE
            | libc::IN_DELETE
            | libc::IN_MOVED_FROM
            | libc::IN_MOVED_TO;
        let watch = unsafe { libc::inotify_add_watch(fd.as_raw_fd(), path.as_ptr(), mask) };
        assert!(watch >= 0);
        Watch(fd)
    }

    fn saw_something(&self) -> bool {
        let mut buffer = [0u8; 4096];
        // SAFETY: the buffer is as long as said.
        let n = unsafe { libc::read(self.0.as_raw_fd(), buffer.as_mut_ptr().cast(), 4096) };
        n > 0
    }
}

/// A database in WAL mode with its last change only in the `-wal` file, held open as a running Vorta holds it.
#[test]
fn reads_what_is_only_in_the_wal_and_never_opens_the_original_for_writing() {
    let t = temp();
    let folder = t.homes.data.join("Vorta");
    let path = database(&folder, "");
    let vorta = rusqlite::Connection::open(&path).unwrap();
    vorta
        .execute_batch(
            "PRAGMA journal_mode = WAL; PRAGMA wal_autocheckpoint = 0;
             UPDATE backupprofilemodel SET name = 'Renamed just now' WHERE id = 1;",
        )
        .unwrap();
    assert!(folder.join("settings.db-wal").metadata().unwrap().len() > 0);

    let before = contents(&folder);
    let watch = Watch::new(&folder);
    let source = &find(&t.homes)[0];
    let imported = read(source, &t.homes).unwrap();
    let keyring =
        VortaKeyring::new(&t.homes, Some(source.clone())).on_bus("unix:path=/nonexistent", false);
    keyring.lookup(&backups_core::Location::new("/srv/old"));

    assert_eq!(imported.profiles[0].name, "Renamed just now");
    assert!(!watch.saw_something(), "the original folder was touched");
    assert_eq!(contents(&folder), before);
    assert_eq!(
        fs::read_dir(&t.homes.scratch).unwrap().count(),
        0,
        "the private copy is gone"
    );
}
