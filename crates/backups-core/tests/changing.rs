//! A repository that other programs work on while the index follows.

mod common;

use backups_core::{ArchiveState, BackupPath, Cancel, Changes, Error, LifeChange, Progress};
use backups_fixture::ARCHIVES;
use common::*;

fn plan() -> BackupPath {
    BackupPath::from("home/ada/Documents/Garden/Garden plan.md")
}

#[test]
fn archives_removed_by_another_program_leave_the_index() {
    let w = world();
    let (session, _) = w.ready();
    let remove = |numbers: &[usize]| {
        for n in numbers {
            w.fixture
                .run(&["delete", &w.fixture.archive(ARCHIVES[*n].0)]);
        }
        let done = w.update(&session);
        assert_eq!(
            (done.removed, done.indexed, done.waiting),
            (numbers.len(), 0, 0)
        );
        same_as_new(&w);
    };
    // From the middle, both ends, and two next to each other.
    remove(&[1]);
    remove(&[6, 7]);
    remove(&[0, 11]);
    let index = w.index();
    let versions = index
        .versions(only_series(&index), &plan())
        .unwrap()
        .versions;
    // Left are backups 2 to 5, 8, 9 and 10. The file was the same in the first four and is gone in the last.
    assert_eq!(
        versions.iter().map(|v| v.archives).collect::<Vec<_>>(),
        [1, 1, 4]
    );

    // A backup after the newest was removed is compared with the one that is newest now.
    w.fixture
        .backup("tern-home-2027-03-11T14:00:00", "2027-03-11T14:00:00");
    assert_eq!(w.update(&session).indexed, 1);
    same_as_new(&w);
    let left: Vec<usize> = vec![2, 3, 4, 5, 8, 9, 10];
    for n in left {
        w.fixture
            .run(&["delete", &w.fixture.archive(ARCHIVES[n].0)]);
    }
    w.fixture.run(&[
        "delete",
        &w.fixture.archive("tern-home-2027-03-11T14:00:00"),
    ]);
    assert_eq!(w.update(&session).removed, 8);
    assert!(w.index().series().unwrap().is_empty());
}

#[test]
fn new_backups_come_in_while_open() {
    let w = world();
    let (session, index) = w.ready();
    w.fixture
        .backup("tern-home-2027-03-11T14:00:00", "2027-03-11T14:00:00");
    std::fs::write(w.fixture.live().join("home/ada/new.txt"), "new").unwrap();
    w.fixture
        .backup("tern-home-2027-03-12T14:00:00", "2027-03-12T14:00:00");
    let mut seen = Vec::new();
    let done = session
        .update(None, &Cancel::new(), &mut |p| {
            if let Progress::Ready { waiting, .. } = p {
                seen.push(waiting);
            }
        })
        .unwrap();
    assert_eq!((done.indexed, seen), (2, vec![1, 0]));
    // An index that was open before sees them.
    assert_eq!(index.archives(only_series(&index)).unwrap().len(), 14);
    let marks = index
        .marks(only_series(&index), &BackupPath::root())
        .unwrap();
    assert_eq!(
        marks[0].changes,
        Changes::Counted {
            added: 1,
            changed: 0,
            deleted: 0,
            folders: 0
        }
    );
    same_as_new(&w);
    assert_eq!(w.update(&session).indexed, 0);
}

#[test]
fn stopping_and_going_on() {
    let w = world();
    let session = w.session();
    let done = session
        .update(Some(1), &Cancel::new(), &mut |_| {})
        .unwrap();
    assert_eq!((done.indexed, done.waiting), (1, 11));
    let index = w.index();
    let series = only_series(&index);
    let all = index.archives(series).unwrap();
    assert_eq!(
        (all[0].state, all[1].state),
        (ArchiveState::Ready, ArchiveState::Waiting)
    );
    assert!(matches!(
        index.list(all[1].id, &plan()),
        Err(Error::NoSuchArchive(_))
    ));
    let marks = index.marks(series, &plan()).unwrap();
    assert!(marks.iter().all(|m| m.changes == Changes::Unknown));
    let life = index.life(series, &plan()).unwrap();
    assert_eq!(
        (life.complete, life.events.len(), life.events[0].what),
        (false, 1, LifeChange::AlreadyThere)
    );

    // Stopped in the middle of the next one.
    let cancel = Cancel::new();
    let stopped = session.update(None, &cancel, &mut |p| {
        if matches!(p, Progress::Ready { waiting: 8, .. }) {
            cancel.cancel();
        }
    });
    assert!(matches!(stopped, Err(Error::Canceled)));
    let ready = || {
        archives(&index)
            .iter()
            .filter(|a| a.state == ArchiveState::Ready)
            .count()
    };
    assert_eq!(ready(), 4);
    let session = w.session();
    assert_eq!(w.update(&session).indexed, 8);
    same_as_new(&w);
}

#[test]
fn two_computers_in_one_repository_are_apart() {
    let w = world();
    std::fs::create_dir_all(w.fixture.live().join("srv/data")).unwrap();
    std::fs::write(w.fixture.live().join("srv/data/x"), "x").unwrap();
    for day in ["2027-03-08", "2027-03-11"] {
        let time = format!("{day}T01:00:00");
        w.fixture.run(&[
            "create",
            "--timestamp",
            &time,
            &w.fixture.archive(&format!("wren-data-{day}")),
            "srv/data",
        ]);
    }
    let session = w.session();
    assert_eq!(w.update(&session).indexed, 14);
    let index = w.index();
    let series = index.series().unwrap();
    let labels: Vec<_> = series
        .iter()
        .map(|s| (s.label.as_str(), s.archives))
        .collect();
    assert_eq!(labels, [("wren-data", 2), ("tern-home", 12)]);
    let top = index
        .list(
            index.archives(series[0].id).unwrap()[0].id,
            &BackupPath::root(),
        )
        .unwrap();
    assert_eq!(
        top.iter().map(|e| e.path.display()).collect::<Vec<_>>(),
        ["srv"]
    );
    let quiet = index.marks(series[0].id, &BackupPath::root()).unwrap();
    assert_eq!(
        quiet[0].changes,
        Changes::Counted {
            added: 0,
            changed: 0,
            deleted: 0,
            folders: 0
        }
    );
    assert!(index.life(series[0].id, &plan()).unwrap().events.is_empty());
    same_as_new(&w);
}

#[test]
fn checkpoints_and_archives_without_files() {
    let w = world();
    let session = w.session();
    w.fixture.backup(
        "tern-home-2027-03-11T14:00:00.checkpoint",
        "2027-03-11T14:00:00",
    );
    std::fs::create_dir_all(w.fixture.live().join("empty")).unwrap();
    let nothing = w.fixture.archive("nothing");
    w.fixture.run(&[
        "create",
        "--timestamp",
        "2027-03-12T14:00:00",
        "--exclude",
        "*",
        &nothing,
        "empty",
    ]);
    assert_eq!(w.update(&session).indexed, 13);
    let index = w.index();
    let nothing = index.series().unwrap()[0].id;
    let id = index.archives(nothing).unwrap()[0].id;
    assert_eq!(index.list(id, &BackupPath::root()).unwrap(), []);
    assert_eq!(index.entry(id, &BackupPath::root()).unwrap().files, 0);
}

#[test]
fn a_path_backed_up_twice_counts_once() {
    let w = world();
    let make = |name: &str, time: &str| {
        let archive = w.fixture.archive(name);
        w.fixture.run(&[
            "create",
            "--timestamp",
            time,
            &archive,
            "home/ada/Documents",
            "home/ada/Documents/Garden",
        ]);
    };
    make("twice-1", "2027-03-11T01:00:00");
    std::fs::write(w.fixture.live().join(plan().to_path()), "once more").unwrap();
    make("twice-2", "2027-03-11T02:00:00");
    make("twice-3", "2027-03-11T03:00:00");
    let session = w.session();
    w.update(&session);
    let index = w.index();
    let twice = index.series().unwrap()[0].id;
    let all = index.archives(twice).unwrap();
    let garden = plan().parent().unwrap();
    let files = |i: usize| index.entry(all[i].id, &garden).unwrap().files;
    let on_disk = walk(&w.fixture.live().join(garden.to_path()));
    let count = on_disk
        .values()
        .filter(|d| d.mode & libc::S_IFMT != libc::S_IFDIR)
        .count() as u64;
    assert_eq!((files(0), files(1), files(2)), (count, count, count));
    let marks: Vec<_> = index
        .marks(twice, &garden)
        .unwrap()
        .iter()
        .map(|m| m.changes)
        .collect();
    let one = |changed| Changes::Counted {
        added: 0,
        changed,
        deleted: 0,
        folders: 0,
    };
    assert_eq!(marks, [one(0), one(1), Changes::Oldest]);
    same_as_new(&w);
}

#[test]
fn another_repository_at_the_same_place_starts_a_new_index() {
    let w = world();
    let (session, _) = w.ready();
    let reader = session.helper_id().unwrap();
    std::fs::remove_dir_all(w.fixture.repo()).unwrap();
    w.fixture.run(&[
        "init",
        "--encryption",
        "repokey-blake2",
        w.fixture.repo().to_str().unwrap(),
    ]);
    w.fixture.backup("fresh-1", "2027-04-01T00:00:00");
    let done = w.update(&session);
    assert_eq!((done.indexed, done.failed), (1, 0));
    // The process that has the key of the old one is gone.
    assert_ne!(session.helper_id(), Some(reader));
    assert_eq!(archives(&w.index()).len(), 1);
}

/// The one archive that has this file is deleted, and its data with it.
#[test]
fn an_archive_that_was_deleted_meanwhile_is_not_called_damaged() {
    let w = world();
    let name = "tern-home-2027-06-01T00:00:00";
    let only_there = BackupPath::from("home/ada/only there.txt");
    w.fixture.write(
        "home/ada/only there.txt",
        b"only in one backup",
        1_800_000_000,
    );
    w.fixture.backup(name, "2027-06-01T00:00:00");
    let delete = || {
        w.fixture.run(&["delete", &w.fixture.archive(name)]);
        w.fixture
            .run(&["compact", w.fixture.repo().to_str().unwrap()]);
    };
    let cancel = Cancel::new();
    let read = |session: &backups_core::Session, id| {
        session.read_file(id, &only_there, None, &mut Vec::new(), &cancel)
    };
    let is_gone = |e: Error, id| {
        assert!(
            matches!(e, Error::NoSuchArchive(gone) if gone == id),
            "{e:?}"
        )
    };

    let (session, index) = w.ready();
    let id = *ids(&index).last().unwrap();
    assert_eq!(read(&session, id).unwrap(), 18);
    delete();
    is_gone(read(&session, id).unwrap_err(), id);
    // The index knows, without an update.
    assert_eq!(archives(&w.index()).len(), 12);

    w.fixture.backup(name, "2027-06-01T00:00:00");
    let done = w.update(&session);
    assert_eq!((done.indexed, done.removed, done.failed), (1, 0, 0));
    let id = *ids(&w.index()).last().unwrap();
    delete();
    let into = w.temp.path().join("into");
    std::fs::create_dir(&into).unwrap();
    let paths = [BackupPath::from("home/ada")];
    is_gone(
        session
            .extract(id, &paths, &into, &cancel, &mut |_| {})
            .unwrap_err(),
        id,
    );
    assert_eq!(archives(&w.index()).len(), 12);

    // Between the listing and the reading of an update.
    w.fixture.backup(name, "2027-06-01T00:00:00");
    let mut listed = false;
    let done = session
        .update(None, &cancel, &mut |p| {
            if matches!(p, Progress::Listed { .. }) && !std::mem::replace(&mut listed, true) {
                delete();
            }
        })
        .unwrap();
    assert_eq!((done.indexed, done.removed, done.failed), (0, 1, 0));
    assert_eq!(archives(&w.index()).len(), 12);
}
