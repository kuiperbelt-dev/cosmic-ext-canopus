//! `Borg` against throwaway repositories and a borg stand-in. Everything is below a temporary folder.

#![allow(clippy::disallowed_methods)]

mod throwaway;

use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::time::Duration;

use backups_core::{BackupPath, Doomed, Error, RepositoryId, Stop, WriteEvent, Wrote};
use backups_fixture::PASSPHRASE;
use backups_make::{Check, Engine};
use throwaway::*;

#[test]
fn a_new_repository_is_made_backed_up_to_and_listed() {
    let w = World::new();
    w.write("Documents/a.txt", b"alpha");
    w.write("Documents/skip/b.txt", b"left out");
    w.write(
        "cache/CACHEDIR.TAG",
        b"Signature: 8a477f597d28d172789f06886806bc55",
    );
    w.write("cache/big", b"left out");
    w.write("x/.nobackup", b"");
    w.write("x/c", b"left out");
    let mut borg = w.borg();
    let prepared = borg.prepare(&w.job(None), true, &Stop::new()).unwrap();
    assert!(prepared.key.unwrap().expose().starts_with(b"BORG_KEY "));
    let config = fs::read_to_string(w.repo().join("config")).unwrap();
    assert!(config.contains("additional_free_space = 2G"), "{config}");

    let mut new = w.new_archive(NAME);
    new.rules = vec![format!("pp:{}/Documents/skip", w.stored_live()).into_bytes()];
    new.if_present = vec![".nobackup".into()];
    let mut last = None;
    let wrote = borg.create(&new, &Stop::new(), &mut |e| {
        if let WriteEvent::Progress { files, bytes, .. } = e {
            last = Some((files, bytes));
        }
    });
    assert!(matches!(wrote, Ok(Wrote::Done)), "{wrote:?}");
    assert_eq!(last, Some((1, 5)), "the counts at the end");

    let listed = borg.list(&Stop::new()).unwrap();
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].name, NAME);
    assert_eq!(w.files_in(NAME), ["Documents/a.txt"]);
    // A second look makes nothing and finds the same repository.
    let again = w
        .borg()
        .prepare(&w.job(Some(&prepared.id)), false, &Stop::new())
        .unwrap();
    assert_eq!(again.id, prepared.id);
    assert!(again.key.is_none());
}

#[test]
fn a_repository_on_a_server_is_written_to() {
    let mut w = World::new();
    w.on_a_server();
    w.write("a", b"alpha");
    let mut borg = w.ready();
    // The room kept free is for a disk of this computer.
    borg.reserve(true, &Stop::new()).unwrap();
    let config = fs::read_to_string(w.repo().join("config")).unwrap();
    assert!(!config.contains("additional_free_space = 2G"), "{config}");
    for name in [NAME, LATER] {
        let wrote = borg.create(&w.new_archive(name), &Stop::new(), &mut |_| {});
        assert!(matches!(wrote, Ok(Wrote::Done)), "{wrote:?}");
    }
    let all = borg.list(&Stop::new()).unwrap();
    let newest = all.iter().find(|a| a.name == LATER).unwrap();
    let tested = borg.test(newest, &[], &Stop::new()).unwrap();
    assert_eq!((tested.files, tested.differ), (1, 0));
    let doomed = Doomed::pick(&all, &|a| a.name == NAME).unwrap();
    borg.remove(doomed, &Stop::new()).unwrap();
    borg.compact(&Stop::new()).unwrap();
    assert!(matches!(borg.check(Check::Part, &Stop::new()), Ok(true)));
    assert_eq!(borg.list(&Stop::new()).unwrap().len(), 1);
}

#[test]
fn a_file_that_cannot_be_read_is_told_and_the_backup_is_good() {
    let w = World::new();
    w.write("fine", b"fine");
    w.write("secret", b"no");
    let secret = w.live().join("secret");
    fs::set_permissions(&secret, fs::Permissions::from_mode(0o0)).unwrap();
    assert!(
        fs::read(&secret).is_err(),
        "the test cannot tell when run as root"
    );
    let mut borg = w.ready();
    let mut unread = Vec::new();
    let wrote = borg.create(&w.new_archive(NAME), &Stop::new(), &mut |e| {
        if let WriteEvent::Unread(path) = e {
            unread.push(path);
        }
    });
    assert!(matches!(wrote, Ok(Wrote::Warned)), "{wrote:?}");
    assert_eq!(unread.len(), 1, "{unread:?}");
    assert_eq!(unread[0].name(), b"secret");
    assert_eq!(borg.list(&Stop::new()).unwrap().len(), 1);
}

#[test]
fn only_the_named_archives_are_removed() {
    let w = World::new();
    w.write("a", b"alpha");
    let mut borg = w.ready();
    // Another program's, one of them a character away from ours.
    let theirs = ["tern-2027-03-09T14:00:00", "Backups-tern-aaaaaaaa-notes"];
    for name in theirs {
        w.theirs(name, "2027-03-09T14:00:00");
    }
    for name in [NAME, LATER] {
        borg.create(&w.new_archive(name), &Stop::new(), &mut |_| {})
            .unwrap();
    }
    let all = borg.list(&Stop::new()).unwrap();
    let doomed = Doomed::pick(&all, &|a| a.name == NAME).unwrap();
    assert!(matches!(borg.remove(doomed, &Stop::new()), Ok(Wrote::Done)));
    borg.compact(&Stop::new()).unwrap();
    let mut left: Vec<String> = borg
        .list(&Stop::new())
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    left.sort();
    assert_eq!(left, [LATER, theirs[1], theirs[0]]);
    // A name that is not there any more is a warning.
    let gone = Doomed::pick(&all, &|a| a.name == NAME).unwrap();
    assert!(matches!(borg.remove(gone, &Stop::new()), Ok(Wrote::Warned)));
    assert_eq!(borg.list(&Stop::new()).unwrap().len(), 3);
}

#[test]
fn vortas_prune_leaves_ours() {
    let w = World::new();
    w.write("a", b"alpha");
    let mut borg = w.ready();
    for (name, time) in [
        ("tern-2027-03-08T14:00:00", "2027-03-08T14:00:00"),
        ("tern-2027-03-09T14:00:00", "2027-03-09T14:00:00"),
    ] {
        w.theirs(name, time);
    }
    for name in [NAME, LATER] {
        borg.create(&w.new_archive(name), &Stop::new(), &mut |_| {})
            .unwrap();
    }
    assert!(w.repo().starts_with(w.temp.path()));
    // What Vorta runs for a profile of the computer `tern`.
    w.fixture.run(&[
        "prune",
        "--glob-archives",
        "tern-*",
        "--keep-last",
        "1",
        w.repo().to_str().unwrap(),
    ]);
    let mut left: Vec<String> = borg
        .list(&Stop::new())
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    left.sort();
    assert_eq!(left, [NAME, LATER, "tern-2027-03-09T14:00:00"]);
}

#[test]
fn a_swapped_repository_gets_nothing() {
    for encryption in ["repokey-blake2", "none"] {
        let w = World::new();
        w.write("a", b"alpha");
        let known = {
            let mut borg = w.ready();
            borg.create(&w.new_archive(NAME), &Stop::new(), &mut |_| {})
                .unwrap();
            w.borg()
                .prepare(&w.job(None), false, &Stop::new())
                .unwrap()
                .id
        };
        assert!(w.repo().starts_with(w.temp.path()));
        fs::rename(w.repo(), w.temp.path().join("ours")).unwrap();
        w.fixture.run(&[
            "init",
            "--encryption",
            encryption,
            w.repo().to_str().unwrap(),
        ]);
        w.theirs("other", "2027-03-09T14:00:00");
        let before = w.repository_files();

        let mut borg = w.borg();
        let said = borg.prepare(&w.job(Some(&known)), true, &Stop::new());
        // Its id gives it away, also when it opens with the same words.
        let prepared = said.unwrap();
        assert_ne!(prepared.id, known);
        assert!(prepared.key.is_none());
        let stop = Stop::new();
        assert!(
            borg.create(&w.new_archive(LATER), &stop, &mut |_| {})
                .is_err()
        );
        let doomed = Doomed::pick(&[info("other")], &|_| true).unwrap();
        assert!(borg.remove(doomed, &stop).is_err());
        assert!(borg.compact(&stop).is_err());
        assert!(borg.reserve(false, &Stop::new()).is_err());
        assert!(borg.check(Check::Part, &stop).is_err());
        assert!(
            before == w.repository_files(),
            "{encryption}: it was written to"
        );

        // One that is not encrypted and claims to be ours.
        if encryption == "none" {
            let config = w.repo().join("config");
            let text = fs::read_to_string(&config).unwrap();
            let theirs = w.borg().prepare(&w.job(Some(&known)), false, &Stop::new());
            fs::write(&config, text.replace(&theirs.unwrap().id.0, &known.0)).unwrap();
            let said = w.borg().prepare(&w.job(Some(&known)), false, &Stop::new());
            assert!(matches!(said, Err(Error::NotTrusted { .. })), "{said:?}");
        }
    }
}

#[test]
fn a_repository_that_is_gone_is_not_made_again() {
    let w = World::new();
    let known = RepositoryId("00".repeat(32));
    let said = w.borg().prepare(&w.job(Some(&known)), false, &Stop::new());
    assert!(matches!(said, Err(Error::NotThere)), "{said:?}");
    assert!(!w.repo().exists());
    fs::create_dir(w.repo()).unwrap();
    let said = w.borg().prepare(&w.job(Some(&known)), false, &Stop::new());
    assert!(matches!(said, Err(Error::NotThere)), "{said:?}");
    assert_eq!(fs::read_dir(w.repo()).unwrap().count(), 0);
}

#[test]
fn a_folder_with_other_things_in_it_is_left_alone() {
    let w = World::new();
    fs::create_dir(w.repo()).unwrap();
    fs::write(w.repo().join("photo.jpg"), b"a photo").unwrap();
    let said = w.borg().prepare(&w.job(None), false, &Stop::new());
    assert!(
        matches!(said, Err(Error::NotARepository { .. })),
        "{said:?}"
    );
    let names: Vec<_> = fs::read_dir(w.repo())
        .unwrap()
        .map(|f| f.unwrap().file_name())
        .collect();
    assert_eq!(names, ["photo.jpg"]);
}

#[test]
fn an_unplugged_disk_gets_no_folder() {
    let mut w = World::new();
    let disk = w.temp.path().join("disk");
    w.on_disk(disk.join("Backups-tern"), "the-disk");
    // The folder it was mounted on is gone.
    let mut borg = w.borg().with_mounts(mounts(&[("/", "the-computer")]));
    let said = borg.prepare(&w.job(None), false, &Stop::new());
    assert!(matches!(said, Err(Error::NotThere)), "{said:?}");
    assert!(!disk.exists());
    // It is still there, empty, on the computer's own disk.
    fs::create_dir(&disk).unwrap();
    let said = borg.prepare(&w.job(None), false, &Stop::new());
    assert!(matches!(said, Err(Error::NotThere)), "{said:?}");
    assert_eq!(fs::read_dir(&disk).unwrap().count(), 0);
    // The disk is there.
    let point = disk.to_str().unwrap();
    let mut borg = w
        .borg()
        .with_mounts(mounts(&[("/", "the-computer"), (point, "the-disk")]));
    borg.prepare(&w.job(None), false, &Stop::new()).unwrap();
    assert!(disk.join("Backups-tern/config").is_file());
}

#[test]
fn check_code_1_is_damage() {
    let w = World::new();
    w.write("a", &noise(1 << 20, 1));
    let mut borg = w.ready();
    borg.create(&w.new_archive(NAME), &Stop::new(), &mut |_| {})
        .unwrap();
    assert!(matches!(borg.check(Check::Part, &Stop::new()), Ok(true)));
    assert!(matches!(borg.check(Check::Newest, &Stop::new()), Ok(true)));
    let newest = borg.list(&Stop::new()).unwrap().remove(0);
    let tested = borg.test(&newest, &[], &Stop::new()).unwrap();
    assert_eq!((tested.files, tested.differ), (1, 0));
    w.damage();
    let said = borg.check(Check::Part, &Stop::new());
    assert!(matches!(said, Err(Error::Damaged { .. })), "{said:?}");
    // A file that does not come out of the backup has not passed the restore test.
    let tested = borg.test(&newest, &[], &Stop::new()).unwrap();
    assert_eq!((tested.files, tested.differ), (1, 1));
}

#[test]
fn a_stop_leaves_a_checkpoint_and_the_next_run_finishes() {
    let w = World::new();
    let big = noise(60 << 20, 2);
    w.write("big", &big);
    let mut borg = w.ready();
    let mut new = w.new_archive(NAME);
    // Slow enough to be stopped in the middle of the file.
    new.compression = "zlib,9".into();
    let stop = Stop::new();
    let said = borg.create(&new, &stop, &mut |e| {
        if let WriteEvent::Progress { bytes, .. } = e
            && bytes > 8 << 20
        {
            stop.stop(Duration::from_secs(60));
        }
    });
    assert!(matches!(said, Err(Error::Canceled)), "{said:?}");
    let after: Vec<String> = borg
        .list(&Stop::new())
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert_eq!(after, [format!("{NAME}.checkpoint")]);

    let mut new = w.new_archive(LATER);
    new.compression = "zlib,1".into();
    let wrote = borg.create(&new, &Stop::new(), &mut |_| {});
    assert!(matches!(wrote, Ok(Wrote::Done)), "{wrote:?}");
    assert!(w.file_in(LATER, "big") == big, "the file is not whole");
}

#[test]
fn the_passphrase_is_only_in_the_pipe() {
    let w = World::new();
    let mut borg = w.stand_in("exit 0");
    borg.prepare(&w.job(Some(&stand_in_id())), false, &Stop::new())
        .unwrap();
    let mut said = Vec::new();
    borg.create(&w.new_archive(NAME), &Stop::new(), &mut |e| {
        said.push(format!("{e:?}"))
    })
    .unwrap();
    let seen = fs::read_to_string(w.temp.path().join("seen")).unwrap();
    assert!(
        seen.contains("create") && seen.contains("BORG_PASSPHRASE_FD="),
        "{seen}"
    );
    assert!(!seen.contains(PASSPHRASE), "{seen}");
    assert!(!said.iter().any(|s| s.contains(PASSPHRASE)));
    // It did get there.
    assert_eq!(
        fs::read_to_string(w.temp.path().join("got")).unwrap(),
        PASSPHRASE
    );
}

#[test]
fn no_repository_is_made_without_a_passphrase() {
    let w = World::new();
    let said = w
        .borg_with_passphrase("")
        .prepare(&w.job(None), false, &Stop::new());
    assert!(matches!(said, Err(Error::PassphraseNeeded)), "{said:?}");
    assert!(!w.repo().exists());
}

/// Run by `a_full_disk_is_said_and_keeps_what_was_there`, in a mount of its own.
#[test]
#[ignore = "needs the private mount that its caller makes"]
fn on_a_small_disk() {
    let disk = std::env::var_os("SMALL_DISK").expect("run by its caller");
    let mut w = World::new();
    w.on_disk(std::path::Path::new(&disk).join("repo"), "small");
    let point = disk.to_str().unwrap().to_string();
    let mut borg = w.borg().with_mounts(mounts(&[(&point, "small")]));
    // The reserve alone is more than this disk.
    borg.prepare(&w.job(None), false, &Stop::new()).unwrap();
    w.write("small", b"kept");
    let said = borg.create(&w.new_archive(NAME), &Stop::new(), &mut |_| {});
    assert!(
        matches!(said, Err(Error::Full)),
        "with the reserve: {said:?}"
    );
    borg.reserve(false, &Stop::new()).unwrap();
    borg.create(&w.new_archive(NAME), &Stop::new(), &mut |_| {})
        .unwrap();

    w.write("large", &noise(64 << 20, 3));
    let said = borg.create(&w.new_archive(LATER), &Stop::new(), &mut |_| {});
    assert!(matches!(said, Err(Error::Full)), "{said:?}");
    let names: Vec<String> = borg
        .list(&Stop::new())
        .unwrap()
        .into_iter()
        .map(|a| a.name)
        .collect();
    assert!(
        names.contains(&NAME.to_string()) && !names.contains(&LATER.to_string()),
        "{names:?}"
    );
    assert_eq!(w.file_in(NAME, "small"), b"kept");
}

#[test]
fn a_full_disk_is_said_and_keeps_what_was_there() {
    let temp = tempfile::tempdir().unwrap();
    let out = std::process::Command::new("unshare")
        .args(["-rm", "sh", "-ec"])
        .arg(r#"mount -t tmpfs -o size=48M tmpfs "$1"; SMALL_DISK="$1" exec "$2" --ignored --exact on_a_small_disk --test-threads=1"#)
        .arg("sh")
        .arg(temp.path())
        .arg(std::env::current_exe().unwrap())
        .output()
        .expect("unshare is needed");
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(
        out.status.success() && said.contains("1 passed"),
        "{said}\n{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[test]
fn the_restore_test_finds_what_differs() {
    let w = World::new();
    let now = now_secs();
    let lately: Vec<String> = (0..30).map(|n| format!("lately/{n}")).collect();
    for (n, name) in lately.iter().enumerate() {
        w.write_at(name, format!("new {n}").as_bytes(), now - 3600);
        w.write_at(
            &format!("older/{n}"),
            format!("old {n}").as_bytes(),
            now - 90 * 86_400,
        );
    }
    w.write_at("huge", &noise(51_000_000, 4), now - 3600);
    let mut borg = w.ready();
    borg.create(&w.new_archive(NAME), &Stop::new(), &mut |_| {})
        .unwrap();
    let newest = borg.list(&Stop::new()).unwrap().remove(0);

    let tested = borg.test(&newest, &[], &Stop::new()).unwrap();
    assert_eq!((tested.files, tested.differ), (20, 0));
    // Other contents with the same size and time, in every file changed lately and in the huge one.
    for (n, name) in lately.iter().enumerate() {
        w.write_at(name, format!("NEW {n}").as_bytes(), now - 3600);
    }
    w.write_at("huge", &noise(51_000_000, 5), now - 3600);
    let tested = borg.test(&newest, &[], &Stop::new()).unwrap();
    // Half of the files are from the lately changed, and the huge one is never one of them.
    assert_eq!((tested.files, tested.differ), (20, 10));
    assert_eq!(tested.names.len(), 10);
    // One bad file among fifty is found each time when it is known.
    for (n, name) in lately.iter().enumerate().skip(1) {
        w.write_at(name, format!("new {n}").as_bytes(), now - 3600);
    }
    let bad = w.live().join("lately/0");
    let bad = [BackupPath::new(
        bad.strip_prefix("/").unwrap().as_os_str().as_bytes(),
    )];
    for _ in 0..5 {
        let tested = borg.test(&newest, &bad, &Stop::new()).unwrap();
        assert_eq!((tested.files, tested.differ), (20, 1));
        assert_eq!(tested.names, bad);
    }
    // A file that was changed in the usual way is not compared.
    for (n, name) in lately.iter().enumerate() {
        w.write_at(name, format!("NEW {n}").as_bytes(), now - 60);
    }
    let tested = borg.test(&newest, &bad, &Stop::new()).unwrap();
    assert_eq!((tested.files, tested.differ), (20, 0));
    assert!(!w.temp.path().join("app/cache/restore-test").exists());
    let stop = Stop::new();
    stop.stop(Duration::ZERO);
    assert!(matches!(
        borg.test(&newest, &[], &stop),
        Err(Error::Canceled)
    ));
}
