mod common;

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;

use backups_core::*;
use backups_restore::*;
use common::*;

/// `plan.md` changed since the backup, `gone.md` deleted since, `same.md` untouched.
fn three_files() -> World {
    let w = World::new();
    put(&w.snap("home/ada/docs/plan.md"), "old plan", OLD);
    put(&w.snap("home/ada/docs/gone.md"), "was here", OLD);
    put(&w.snap("home/ada/docs/same.md"), "same", OLD);
    put(&w.live("home/ada/docs/plan.md"), "new plan", NEW);
    put(&w.live("home/ada/docs/same.md"), "same", OLD);
    w
}

#[test]
fn a_folder_where_it_was_merges_and_keeps_both_by_default() {
    let w = three_files();
    let plan = w.plan(&["home/ada/docs"], Target::Original);
    let docs = w.live("home/ada/docs");

    let shown: Vec<_> = plan
        .items
        .iter()
        .map(|i| {
            let c = i.conflict.as_ref().map(|c| (c.newer, c.same, c.size));
            (i.dest.clone(), c, i.choice)
        })
        .collect();
    assert_eq!(
        shown,
        [
            (docs.join("gone.md"), None, Choice::KeepBoth),
            (
                docs.join("plan.md"),
                Some((Newer::Current, false, 8)),
                Choice::KeepBoth
            ),
            (
                docs.join("same.md"),
                Some((Newer::Neither, true, 4)),
                Choice::Skip
            ),
        ]
    );
    assert_eq!(plan.items[1].new_name, docs.join("plan (Mar 8, 11 PM).md"));
    assert_eq!(plan.size(), 16);
    assert_eq!(plan.short_of_space(), None);

    let report = w.run(&plan);
    assert_eq!(
        names(&docs),
        ["gone.md", "plan (Mar 8, 11 PM).md", "plan.md", "same.md"]
    );
    assert_eq!(read(&docs.join("plan.md")), "new plan");
    assert_eq!(read(&docs.join("plan (Mar 8, 11 PM).md")), "old plan");
    assert_eq!(read(&docs.join("gone.md")), "was here");
    let done: Vec<_> = report.outcomes.iter().map(|o| o.done.clone()).collect();
    assert_eq!(done, [Done::Restored, Done::Restored, Done::Skipped]);
    assert_eq!(report.outcomes[1].dest, docs.join("plan (Mar 8, 11 PM).md"));
    assert!(!w.data_home().join("Trash").exists());
    w.assert_no_staging();
}

#[test]
fn replace_moves_the_current_file_to_the_trash() {
    let w = three_files();
    let docs = w.live("home/ada/docs");
    let mut plan = w.plan(&["home/ada/docs"], Target::Original);
    plan.choose_all(Choice::Replace);
    assert_eq!(
        plan.items[2].choice,
        Choice::Skip,
        "identical stays skipped"
    );
    let report = w.run(&plan);

    assert_eq!(names(&docs), ["gone.md", "plan.md", "same.md"]);
    assert_eq!(read(&docs.join("plan.md")), "old plan");
    let trash = w.data_home().join("Trash");
    assert_eq!(read(&trash.join("files/plan.md")), "new plan");
    let info = read(&trash.join("info/plan.md.trashinfo"));
    let lines: Vec<&str> = info.lines().collect();
    assert_eq!(lines[0], "[Trash Info]");
    assert_eq!(lines[1], format!("Path={}", docs.join("plan.md").display()));
    assert_eq!(lines[2].len(), "DeletionDate=2027-03-10T15:00:00".len());
    assert_eq!(
        report.outcomes[1].trashed,
        Some(trash.join("files/plan.md"))
    );

    let last = w.restorer().last().unwrap().unwrap();
    assert_eq!(last.placed, [docs.join("gone.md"), docs.join("plan.md")]);
    assert_eq!(
        last.trashed,
        [(docs.join("plan.md"), trash.join("files/plan.md"))]
    );

    // A restore that changes nothing keeps that.
    let mut again = w.plan(&["home/ada/docs/plan.md"], Target::Original);
    again.choose_all(Choice::Skip);
    w.run(&again);
    assert_eq!(w.restorer().last().unwrap().unwrap(), last);
}

#[test]
fn skip_changes_nothing() {
    let w = three_files();
    let mut plan = w.plan(&["home/ada/docs/plan.md"], Target::Original);
    plan.choose_all(Choice::Skip);
    assert_eq!(plan.size(), 0);
    let report = w.run(&plan);
    assert_eq!(report.outcomes[0].done, Done::Skipped);
    assert_eq!(read(&w.live("home/ada/docs/plan.md")), "new plan");
    assert_eq!(w.restorer().last().unwrap(), None);
    w.assert_no_staging();
}

#[test]
fn a_folder_where_a_file_is_and_a_file_where_a_folder_is() {
    let w = World::new();
    put(&w.snap("home/ada/a/inside"), "in the folder", OLD);
    put(&w.snap("home/ada/b"), "a file", OLD);
    put(&w.live("home/ada/a"), "now a file", NEW);
    put(&w.live("home/ada/b/deep/keep"), "now a folder", NEW);
    let ada = w.live("home/ada");
    let mut plan = w.plan(&["home/ada"], Target::Original);
    let kinds: Vec<_> = plan
        .items
        .iter()
        .map(|i| (i.kind, i.conflict.as_ref().unwrap().kind))
        .collect();
    assert_eq!(
        kinds,
        [(Kind::Folder, Kind::File), (Kind::File, Kind::Folder)]
    );
    plan.choose_all(Choice::Replace);
    w.run(&plan);
    assert_eq!(read(&ada.join("a/inside")), "in the folder");
    assert_eq!(read(&ada.join("b")), "a file");
    let trashed = w.data_home().join("Trash/files");
    assert_eq!(read(&trashed.join("a")), "now a file");
    assert_eq!(read(&trashed.join("b/deep/keep")), "now a folder");
    w.assert_no_staging();
}

#[test]
fn a_link_in_the_way_is_never_followed() {
    let w = World::new();
    put(&w.snap("home/ada/docs/file"), "from the backup", OLD);
    put(&w.snap("home/ada/note"), "note", OLD);
    let outside = w.dir.path().join("outside");
    put(&outside.join("file"), "not to be touched", NEW);
    link(&outside, &w.live("home/ada/docs"));
    link(outside.join("file"), &w.live("home/ada/note"));

    let mut plan = w.plan(&["home/ada"], Target::Original);
    assert_eq!(plan.items.len(), 2);
    for item in &plan.items {
        assert_eq!(item.conflict.as_ref().unwrap().kind, Kind::Symlink);
    }
    plan.choose_all(Choice::Replace);
    w.run(&plan);

    assert_eq!(names(&outside), ["file"]);
    assert_eq!(read(&outside.join("file")), "not to be touched");
    assert_eq!(read(&w.live("home/ada/docs/file")), "from the backup");
    assert!(!w.live("home/ada/note").is_symlink());
    assert!(w.data_home().join("Trash/files/docs").is_symlink());
}

struct Dots(World);

impl Listing for Dots {
    fn entry(&self, a: ArchiveId, path: &BackupPath) -> Result<Entry> {
        let mut entry = self.0.entry(a, &BackupPath::from("home/ada/x"))?;
        entry.path = path.clone();
        Ok(entry)
    }
    fn list(&self, a: ArchiveId, _: &BackupPath) -> Result<Vec<Entry>> {
        Ok(vec![self.entry(a, &BackupPath::from("home/ada/docs/.."))?])
    }
}

#[test]
fn names_that_lead_elsewhere_are_refused() {
    let w = World::new();
    put(&w.snap("home/ada/x"), "x", OLD);
    fs::create_dir_all(w.live("home/ada/docs")).unwrap();
    let w = Dots(w);
    for chosen in ["home/ada/../../escape", "home/ada/docs"] {
        // The second is a folder whose listing holds `..`.
        let listing = DotsFolder(&w);
        let request = Request {
            archive: ArchiveId([7; 32]),
            paths: vec![BackupPath::from(chosen)],
            target: Target::Original,
            label: LABEL.into(),
        };
        let plan = plan(
            &listing,
            &LiveRoot::new(w.0.dir.path().join("root")),
            &request,
            &Cancel::new(),
        )
        .unwrap();
        assert_eq!(plan.items.len(), 1, "{chosen}");
        assert_eq!(plan.items[0].blocked, Some(Blocked::BadName), "{chosen}");
        let report = w.0.run(&plan);
        assert_eq!(
            report.outcomes[0].done,
            Done::Failed(Failure::Blocked(Blocked::BadName))
        );
    }
    assert!(!w.0.dir.path().join("escape").exists());
}

struct DotsFolder<'a>(&'a Dots);

impl Listing for DotsFolder<'_> {
    fn entry(&self, a: ArchiveId, path: &BackupPath) -> Result<Entry> {
        let mut entry = self.0.entry(a, path)?;
        if path.name() == b"docs" {
            entry.kind = Kind::Folder;
        }
        Ok(entry)
    }
    fn list(&self, a: ArchiveId, folder: &BackupPath) -> Result<Vec<Entry>> {
        self.0.list(a, folder)
    }
}

#[test]
fn beside_the_current_folder_and_into_another_folder() {
    let w = three_files();
    let plan = w.plan(&["home/ada/docs"], Target::NextTo);
    assert_eq!(plan.items.len(), 1);
    assert_eq!(plan.items[0].files, 3);
    w.run(&plan);
    let beside = w.live("home/ada/docs (Mar 8, 11 PM)");
    assert_eq!(names(&beside), ["gone.md", "plan.md", "same.md"]);
    assert_eq!(read(&w.live("home/ada/docs/plan.md")), "new plan");

    // Two chosen files of one name, into one folder.
    put(&w.snap("home/ada/old/plan.md"), "another plan", OLD);
    let into = w.dir.path().join("into");
    fs::create_dir(&into).unwrap();
    let plan = w.plan(
        &["home/ada/old/plan.md", "home/ada/docs/plan.md"],
        Target::Folder(into.clone()),
    );
    w.run(&plan);
    assert_eq!(names(&into), ["plan (Mar 8, 11 PM).md", "plan.md"]);
    assert_eq!(read(&into.join("plan.md")), "old plan");
    assert_eq!(read(&into.join("plan (Mar 8, 11 PM).md")), "another plan");
    w.assert_no_staging();
}

#[test]
fn what_is_in_a_folder_comes_back_as_it_was() {
    let w = World::new();
    let odd = OsStr::from_bytes(b"caf\xe9 \n name");
    let snap = w.snap("home/ada/p");
    put(&snap.join("tool"), "#!/bin/sh", OLD);
    chmod(&snap.join("tool"), 0o6755);
    put(&snap.join(odd), "odd", OLD);
    put(&snap.join("one"), "linked", OLD);
    fs::hard_link(snap.join("one"), snap.join("two")).unwrap();
    link("../somewhere/else", &snap.join("link"));
    fs::create_dir(snap.join("empty")).unwrap();
    put(&snap.join("locked/inside"), "read only", OLD);
    chmod(&snap.join("locked"), 0o555);
    set_time(&snap.join("locked"), OLD);
    set_time(&snap.join("empty"), OLD);
    let attribute = c"user.note";
    let file = std::ffi::CString::new(snap.join("one").as_os_str().as_bytes()).unwrap();
    // SAFETY: C strings and a value of the length given.
    let set = unsafe {
        libc::setxattr(
            file.as_ptr(),
            attribute.as_ptr(),
            b"hi".as_ptr().cast(),
            2,
            0,
        )
    };
    assert_eq!(set, 0, "the temp folder has no extended attributes");

    let report = w.run(&w.plan(&["home/ada/p"], Target::Original));
    assert_eq!(report.outcomes[0].done, Done::Restored);

    let p = w.live("home/ada/p");
    assert_eq!(mode(&p.join("tool")), 0o755, "no set-ID bits");
    assert_eq!(read(&p.join(odd)), "odd");
    let (one, two) = (
        p.join("one").metadata().unwrap(),
        p.join("two").metadata().unwrap(),
    );
    assert_eq!(one.ino(), two.ino());
    assert_eq!(one.mtime(), OLD);
    assert_eq!(
        fs::read_link(p.join("link")).unwrap(),
        std::path::Path::new("../somewhere/else")
    );
    assert_eq!(names(&p.join("empty")), Vec::<String>::new());
    assert_eq!(p.join("empty").metadata().unwrap().mtime(), OLD);
    assert_eq!(mode(&p.join("locked")), 0o555);
    assert_eq!(p.join("locked").metadata().unwrap().mtime(), OLD);
    let file = std::ffi::CString::new(p.join("one").as_os_str().as_bytes()).unwrap();
    let mut value = [0u8; 8];
    // SAFETY: C strings and a buffer of the length given.
    let got = unsafe {
        libc::getxattr(
            file.as_ptr(),
            attribute.as_ptr(),
            value.as_mut_ptr().cast(),
            8,
        )
    };
    assert_eq!(&value[..got.max(0) as usize], b"hi");
    w.assert_no_staging();
    chmod(&p.join("locked"), 0o755);
    chmod(&snap.join("locked"), 0o755);
}

#[test]
fn without_a_trash_the_current_file_stays() {
    let w = three_files();
    // A file where the data folder should be: no Trash can be made.
    fs::remove_dir(w.data_home()).unwrap();
    fs::write(w.data_home(), "").unwrap();
    let mut plan = w.plan(&["home/ada/docs/plan.md"], Target::Original);
    plan.choose_all(Choice::Replace);
    let report = w.run(&plan);
    assert!(matches!(
        report.outcomes[0].done,
        Done::Failed(Failure::NoTrash(_))
    ));
    assert_eq!(read(&w.live("home/ada/docs/plan.md")), "new plan");
    assert_eq!(names(&w.live("home/ada/docs")), ["plan.md", "same.md"]);
    w.assert_no_staging();
}

/// An extract that stops the way a test says, after writing something.
struct Stops<'a> {
    world: &'a World,
    how: fn() -> Error,
}

impl Extract for Stops<'_> {
    fn extract(
        &self,
        a: ArchiveId,
        paths: &[BackupPath],
        staging: &std::path::Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(ExtractProgress),
    ) -> Result<Extracted> {
        self.world.extract(a, paths, staging, cancel, progress)?;
        Err((self.how)())
    }
}

#[test]
fn a_full_disk_while_extracting_changes_nothing() {
    let w = three_files();
    let mut plan = w.plan(&["home/ada/docs"], Target::Original);
    plan.choose_all(Choice::Replace);
    let source = Stops {
        world: &w,
        how: || Error::Io(std::io::Error::from_raw_os_error(libc::ENOSPC)),
    };
    let error = w
        .restorer()
        .run(&source, &plan, &Cancel::new(), &mut |_| {})
        .unwrap_err();
    assert_eq!(error.code(), "io");
    assert_eq!(names(&w.live("home/ada/docs")), ["plan.md", "same.md"]);
    assert_eq!(read(&w.live("home/ada/docs/plan.md")), "new plan");
    w.assert_no_staging();
}

#[test]
fn canceled_between_two_files() {
    let w = three_files();
    let plan = w.plan(&["home/ada/docs"], Target::Original);
    let cancel = Cancel::new();
    let report = w
        .restorer()
        .run(&w, &plan, &cancel, &mut |p| {
            if p == (RestoreProgress::Placing { done: 0, total: 2 }) {
                cancel.cancel();
            }
        })
        .unwrap();
    assert!(report.canceled);
    let done: Vec<_> = report.outcomes.iter().map(|o| o.done.clone()).collect();
    assert_eq!(done, [Done::Restored, Done::NotDone, Done::Skipped]);
    assert_eq!(
        names(&w.live("home/ada/docs")),
        ["gone.md", "plan.md", "same.md"]
    );
    w.assert_no_staging();
}

/// Says that one file could not be read in full, leaving it there in part or not, as the extractor says.
struct Damaged<'a> {
    world: &'a World,
    left: bool,
}

impl Extract for Damaged<'_> {
    fn extract(
        &self,
        a: ArchiveId,
        paths: &[BackupPath],
        staging: &std::path::Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(ExtractProgress),
    ) -> Result<Extracted> {
        let mut done = self.world.extract(a, paths, staging, cancel, progress)?;
        let file = staging.join("home/ada/docs/plan.md");
        if self.left {
            fs::write(file, "half").unwrap();
        } else {
            fs::remove_file(file).unwrap();
        }
        done.failed.push(NotExtracted {
            path: BackupPath::from("home/ada/docs/plan.md"),
            why: "bad chunk".into(),
            left: self.left,
        });
        Ok(done)
    }
}

#[test]
fn a_file_borg_could_not_read_is_not_restored() {
    for left in [true, false] {
        let w = three_files();
        fs::remove_dir_all(w.live("home/ada/docs")).unwrap();
        for chosen in ["home/ada/docs", "home/ada/docs/plan.md"] {
            let plan = w.plan(&[chosen], Target::Original);
            let source = Damaged { world: &w, left };
            let report = w
                .restorer()
                .run(&source, &plan, &Cancel::new(), &mut |_| {})
                .unwrap();
            let said: Vec<_> = report
                .outcomes
                .iter()
                .filter(|o| matches!(o.done, Done::Failed(_)))
                .collect();
            assert_eq!(said.len(), 1, "{chosen}");
            let bad = said[0];
            assert_eq!(bad.done, Done::Failed(Failure::Extract("bad chunk".into())));
            assert_eq!(bad.dest, w.live("home/ada/docs/plan.md"), "{chosen}");
            assert!(!w.live("home/ada/docs/plan.md").exists(), "{chosen}");
        }
        assert_eq!(names(&w.live("home/ada/docs")), ["gone.md", "same.md"]);
        w.assert_no_staging();
    }
}

#[test]
fn leftovers_of_a_crash_are_removed_and_nothing_else() {
    let w = three_files();
    struct Crash<'a>(&'a World);
    impl Extract for Crash<'_> {
        fn extract(
            &self,
            _: ArchiveId,
            _: &[BackupPath],
            staging: &std::path::Path,
            _: &Cancel,
            _: &mut dyn FnMut(ExtractProgress),
        ) -> Result<Extracted> {
            // While a restore runs, its folder is left alone.
            assert_eq!(self.0.restorer().clean_up(), 0);
            put(&staging.join("half/way"), "half", OLD);
            chmod(&staging.join("half"), 0o500);
            panic!("made-up crash");
        }
    }
    let docs = w.live("home/ada/docs");
    // Looks like one of ours, but no note knows of it.
    put(&docs.join(".backups-restore-mine/keep"), "keep", OLD);
    let plan = w.plan(&["home/ada/docs/gone.md"], Target::Original);
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        w.restorer()
            .run(&Crash(&w), &plan, &Cancel::new(), &mut |_| {})
    }));
    assert!(crashed.is_err());
    assert_eq!(names(&docs).len(), 4);

    // A note pointing at a folder that does not carry its marker.
    let other = w.dir.path().join(".backups-restore-abc");
    put(&other.join("precious"), "precious", OLD);
    fs::write(
        w.dir.path().join("app/data/restore/staging-abc"),
        [other.as_os_str().as_bytes(), b"\x000"].concat(),
    )
    .unwrap();

    // A program another test is just starting can hold the crashed restore's lock for an instant.
    let removed = (0..100).find_map(|_| {
        std::thread::sleep(std::time::Duration::from_millis(20));
        Some(w.restorer().clean_up()).filter(|n| *n > 0)
    });
    assert_eq!(removed, Some(1));
    assert_eq!(
        names(&docs),
        [".backups-restore-mine", "plan.md", "same.md"]
    );
    assert_eq!(read(&other.join("precious")), "precious");
}

#[test]
fn folders_made_on_the_way_are_as_private_as_in_the_backup() {
    let w = World::new();
    put(&w.snap("home/ada/.secret/keys/token"), "token", OLD);
    put(&w.snap("home/ada/.secret/readme"), "readme", OLD);
    put(&w.snap("home/ada/open/shared/file"), "file", OLD);
    chmod(&w.snap("home/ada/.secret"), 0o700);
    chmod(&w.snap("home/ada/.secret/keys"), 0o500);
    chmod(&w.snap("home/ada/open"), 0o755);
    chmod(&w.snap("home/ada/open/shared"), 0o2750);
    let paths = [
        "home/ada/.secret/keys/token",
        "home/ada/.secret/readme",
        "home/ada/open/shared/file",
    ];
    let report = w.run(&w.plan(&paths, Target::Original));
    assert!(report.outcomes.iter().all(|o| o.done == Done::Restored));
    assert_eq!(mode(&w.live("home/ada/.secret")), 0o700);
    assert_eq!(mode(&w.live("home/ada/.secret/keys")), 0o500);
    assert_eq!(mode(&w.live("home/ada/open")), 0o755);
    assert_eq!(mode(&w.live("home/ada/open/shared")), 0o2750);
    // Writable again, so that the temp folder can be removed.
    chmod(&w.live("home/ada/.secret/keys"), 0o700);
    chmod(&w.snap("home/ada/.secret/keys"), 0o700);
}
