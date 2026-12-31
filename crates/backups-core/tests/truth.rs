//! Every archive as this app sees it against what borg itself lists and extracts.

mod common;

use std::collections::BTreeMap;
use std::fs;

use backups_core::{ArchiveId, BackupPath, Cancel, Entry, Index, Kind};
use backups_fixture::ARCHIVES;
use common::*;

/// Every entry of an archive, found by going from folder to folder.
fn all(index: &Index, archive: ArchiveId) -> BTreeMap<Vec<u8>, Entry> {
    let mut found = BTreeMap::new();
    let mut todo = vec![BackupPath::root()];
    while let Some(folder) = todo.pop() {
        for e in index.list(archive, &folder).unwrap() {
            if e.kind == Kind::Folder {
                todo.push(e.path.clone());
            }
            assert_eq!(index.entry(archive, &e.path).unwrap(), e);
            found.insert(e.path.as_bytes().to_vec(), e);
        }
    }
    found
}

#[test]
fn every_archive_is_what_borg_extracts() {
    let w = world();
    let (session, index) = w.ready();
    let archives = archives(&index);
    assert_eq!(
        archives.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(),
        ARCHIVES.map(|a| a.0)
    );
    for a in &archives {
        let (theirs, ours) = (w.temp.path().join("theirs"), w.temp.path().join("ours"));
        w.borg_extract(&a.name, &theirs);
        fs::create_dir(&ours).unwrap();
        let theirs_now = walk(&theirs);

        let listed = all(&index, a.id);
        assert_eq!(
            listed.keys().collect::<Vec<_>>(),
            theirs_now.keys().collect::<Vec<_>>(),
            "{}",
            a.name
        );
        for (path, e) in &listed {
            let disk = &theirs_now[path];
            let shown = String::from_utf8_lossy(path);
            if path == b"home" {
                assert_eq!(e.mtime, None);
            } else {
                assert_eq!(
                    (e.mode, e.mtime.unwrap().0),
                    (disk.mode, disk.mtime),
                    "{shown}"
                );
            }
            assert_eq!(
                e.target.as_ref().map(|t| &t.0),
                disk.target.as_ref(),
                "{shown}"
            );
            assert_eq!(e.hard_link, disk.first_name.is_some(), "{shown}");
            if e.kind == Kind::File {
                assert_eq!(e.size, disk.size, "{shown}");
                let mut contents = Vec::new();
                let n = session
                    .read_file(a.id, &e.path, None, &mut contents, &Cancel::new())
                    .unwrap();
                assert_eq!((n, &contents), (disk.size, &disk.contents), "{shown}");
            }
            if e.kind == Kind::Folder {
                let inside = || {
                    let mut below = path.clone();
                    below.push(b'/');
                    theirs_now.iter().filter(move |(p, d)| {
                        p.starts_with(&below) && d.mode & libc::S_IFMT != libc::S_IFDIR
                    })
                };
                assert_eq!(e.files, inside().count() as u64, "{shown}");
                let files = inside().filter(|(_, d)| d.mode & libc::S_IFMT == libc::S_IFREG);
                let links = inside().filter(|(_, d)| d.target.is_some()).count();
                assert_eq!(
                    e.size,
                    files.map(|(_, d)| d.size).sum::<u64>(),
                    "{shown} with {links} links"
                );
            }
        }

        let done = session
            .extract(
                a.id,
                &[BackupPath::root()],
                &ours,
                &Cancel::new(),
                &mut |_| {},
            )
            .unwrap();
        assert!(
            done.failed.is_empty() && done.missing.is_empty(),
            "{done:?}"
        );
        let mut ours_now = walk(&ours);
        assert_eq!(
            done.files,
            theirs_now
                .values()
                .filter(|d| d.mode & libc::S_IFMT != libc::S_IFDIR)
                .count() as u64
        );
        for (path, disk) in &theirs_now {
            let mut mine = ours_now.remove(path).unwrap();
            if path == b"home" {
                // Not in the backup; borg makes it with today's time and permissions.
                (mine.mode, mine.mtime) = (disk.mode, disk.mtime);
            }
            assert!(
                mine == *disk,
                "{}: {} against {}",
                String::from_utf8_lossy(path),
                brief(&mine),
                brief(disk)
            );
        }
        assert!(ours_now.is_empty());
        fs::remove_dir_all(&theirs).unwrap();
        fs::remove_dir_all(&ours).unwrap();
    }
}

fn brief(d: &OnDisk) -> String {
    format!(
        "{:o} {} {} {:?} {:?} {:?}",
        d.mode, d.size, d.mtime, d.target, d.first_name, d.note
    )
}

#[test]
fn the_folders_that_were_backed_up_are_told_apart_from_the_way_to_them() {
    let w = world();
    w.fixture
        .write("srv/photos/one.jpg", b"made up", 1_800_000_000);
    w.fixture.run(&[
        "create",
        "--timestamp",
        "2027-06-01T00:00:00",
        &w.fixture.archive("two-folders"),
        "home/ada",
        "srv/photos",
    ]);
    w.update(&w.session());
    let index = w.index();
    let series = index.series().unwrap()[0].id;
    let newest = index.archives(series).unwrap()[0].id;
    assert_eq!(
        index.roots(newest).unwrap(),
        [BackupPath::from("home/ada"), BackupPath::from("srv/photos")]
    );
}

#[test]
fn two_backups_differ_by_what_was_added_changed_and_deleted() {
    use backups_core::{Between, What};
    let w = world();
    let write = |path: &str, contents: &str, mtime| {
        w.fixture
            .write(&format!("srv/cmp/{path}"), contents.as_bytes(), mtime)
    };
    let backup = |n: u32| {
        w.fixture.run(&[
            "create",
            "--timestamp",
            &format!("2027-06-0{n}T00:00:00"),
            &w.fixture.archive(&format!("cmp-{n}")),
            "srv/cmp",
        ]);
    };
    let gone = |path: &str| fs::remove_file(w.fixture.live().join("srv/cmp").join(path)).unwrap();
    write("same", "same", 1_800_000_000);
    write("grows", "0123456789", 1_800_000_000);
    write("goes", "12345", 1_800_000_000);
    write("becomes a folder", "1234567", 1_800_000_000);
    backup(1);
    write("grows", "01234567890123456789", 1_800_000_100);
    write("new", "123", 1_800_000_100);
    gone("goes");
    gone("becomes a folder");
    write("becomes a folder/inside", "123456", 1_800_000_100);
    backup(2);
    write("grows", "012345678901234567890123456789", 1_800_000_200);
    backup(3);
    w.update(&w.session());

    let index = w.index();
    let series = index.series().unwrap();
    let series = series.iter().find(|s| s.label == "cmp").unwrap();
    let id = |n: usize| index.archives(series.id).unwrap()[3 - n].id;
    let between = |a, b, folder: &str| {
        let Between::Changed(c) = index
            .between(id(a), id(b), &BackupPath::from(folder))
            .unwrap()
        else {
            panic!("not compared");
        };
        let files: Vec<_> = c
            .files
            .iter()
            .map(|f| {
                let name = String::from_utf8_lossy(f.path.name()).into_owned();
                (name, f.what, f.size, f.grown)
            })
            .collect();
        ((c.added, c.changed, c.deleted, c.grown), files)
    };
    let file = |name: &str, what, size, grown| (name.to_string(), what, size, grown);
    // Two apart: the file that changed twice is there once.
    let two_apart = (
        (2, 1, 2, 17),
        vec![
            file("grows", What::Changed, 30, 20),
            file("becomes a folder", What::Deleted, 7, -7),
            file("inside", What::Added, 6, 6),
            file("goes", What::Deleted, 5, -5),
            file("new", What::Added, 3, 3),
        ],
    );
    assert_eq!(between(1, 3, ""), two_apart);
    assert_eq!(between(3, 1, "srv"), two_apart);
    assert_eq!(
        between(2, 3, "srv/cmp"),
        ((0, 1, 0, 10), vec![file("grows", What::Changed, 30, 10)])
    );
    assert_eq!(
        between(1, 2, "srv/cmp/becomes a folder"),
        ((1, 0, 0, 6), vec![file("inside", What::Added, 6, 6)])
    );
    // What deleting the second one loses, alone and when the third one goes too.
    assert_eq!(index.only_here(id(2), &[]).unwrap(), Some((1, 20)));
    assert_eq!(index.only_here(id(2), &[id(3)]).unwrap(), Some((3, 29)));
}
