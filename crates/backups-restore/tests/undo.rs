mod common;

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::PathBuf;

use backups_core::{AppDirs, Cancel};
use backups_restore::*;
use common::*;

/// Replaces `plan.md`, brings back `gone.md` and restores a folder that is not there.
fn restored() -> World {
    let w = World::new();
    put(&w.snap("home/ada/docs/plan.md"), "old plan", OLD);
    put(&w.snap("home/ada/docs/gone.md"), "was here", OLD);
    put(&w.snap("home/ada/new/deep/x"), "x", OLD);
    put(&w.live("home/ada/docs/plan.md"), "new plan", NEW);
    let mut plan = w.plan(
        &[
            "home/ada/docs/plan.md",
            "home/ada/docs/gone.md",
            "home/ada/new/deep/x",
        ],
        Target::Original,
    );
    plan.choose_all(Choice::Replace);
    w.run(&plan);
    w
}

#[test]
fn undo_puts_everything_back_as_it_was() {
    let w = restored();
    let undone = w.restorer().undo(true).unwrap();
    let docs = w.live("home/ada/docs");

    assert_eq!(names(&docs), ["plan.md"]);
    assert_eq!(read(&docs.join("plan.md")), "new plan");
    // Folders the restore made are gone again.
    assert!(!w.live("home/ada/new").exists());
    assert_eq!(undone.removed, 3);
    assert_eq!(undone.brought_back, 1);
    assert_eq!(undone.failed, []);
    // What the restore had put there is in the Trash, not deleted.
    let trash = w.data_home().join("Trash/files");
    assert_eq!(names(&trash), ["gone.md", "plan.md.2", "x"]);
    assert_eq!(read(&trash.join("plan.md.2")), "old plan");
    // Undoing twice does nothing.
    assert_eq!(w.restorer().last().unwrap(), None);
    assert_eq!(w.restorer().undo(true).unwrap(), Undone::default());
}

#[test]
fn undo_leaves_what_has_since_been_put_in_the_way() {
    let w = restored();
    let docs = w.live("home/ada/docs");
    fs::remove_file(docs.join("plan.md")).unwrap();
    // The restored file is gone and a folder is where it was, holding the user's own work.
    put(&docs.join("plan.md/mine"), "mine", NEW);
    // A folder the restore made has something else in it now.
    put(&w.live("home/ada/new/deep/mine"), "mine", NEW);

    let undone = w.restorer().undo(true).unwrap();
    assert_eq!(read(&w.live("home/ada/new/deep/mine")), "mine");
    let trash = w.data_home().join("Trash/files");
    // The folder in the way goes to the Trash like anything else at that place, and the old file comes back.
    assert_eq!(read(&docs.join("plan.md")), "new plan");
    assert_eq!(read(&trash.join("plan.md.2/mine")), "mine");
    assert_eq!(undone.failed, []);
}

#[test]
fn a_file_changed_since_it_was_restored_stays_unless_asked() {
    let w = restored();
    let docs = w.live("home/ada/docs");
    fs::write(docs.join("plan.md"), "old plan, and more since").unwrap();

    assert_eq!(
        w.restorer().last().unwrap().unwrap().edited,
        [docs.join("plan.md")]
    );
    let undone = w.restorer().undo(false).unwrap();
    assert_eq!(undone.kept, [docs.join("plan.md")]);
    assert_eq!((undone.removed, undone.brought_back), (2, 0));
    assert_eq!(names(&docs), ["plan.md"]);
    assert_eq!(read(&docs.join("plan.md")), "old plan, and more since");

    // Asked for, it goes, and what it had replaced comes back.
    let undone = w.restorer().undo(true).unwrap();
    assert_eq!((undone.removed, undone.brought_back), (1, 1));
    assert_eq!(read(&docs.join("plan.md")), "new plan");
    assert_eq!(w.restorer().last().unwrap(), None);
}

#[test]
fn a_cut_off_move_on_a_disk_that_is_away_stays_on_record_through_undo() {
    let w = restored();
    let away = "/nowhere/usb/plan.md";
    // A move to a disk that is not there: no folder of the path is on the file system the line names.
    let line = serde_json::json!({"AboutPlace": {
        "dest": away.as_bytes(), "ino": 1, "stamp": {"count": 1, "bytes": 3, "newest": [0, 0]}, "disk": u64::MAX,
    }});
    let journal = AppDirs::below(&w.dir.path().join("app"))
        .data
        .join("restore/last-restore");
    let mut file = OpenOptions::new().append(true).open(journal).unwrap();
    writeln!(file, "{line}").unwrap();

    let undone = w.restorer().undo(false).unwrap();
    assert_eq!(undone.undecided, [PathBuf::from(away)]);
    assert_eq!((undone.removed, undone.brought_back), (3, 1));
    let left = w.restorer().last().unwrap().unwrap();
    assert_eq!(left.undecided, [PathBuf::from(away)]);
    assert!(left.placed.is_empty() && left.trashed.is_empty());
}

/// A home is brought in two runs, the first of which was stopped. Another one later is undone by itself.
#[test]
fn undo_takes_back_what_a_stopped_restore_and_the_one_after_it_did() {
    let w = World::new();
    put(&w.snap("home/ada/a.md"), "old", OLD);
    put(&w.snap("home/ada/b.md"), "old", OLD);
    put(&w.snap("home/ada/c.md"), "old", OLD);
    let bo = w.live("home/bo");
    put(&bo.join("a.md"), "here", NEW);
    let bring = |name: &str| {
        let mut plan = w.plan(
            &[name],
            Target::Moved(moved(&"home/ada".into(), bo.clone())),
        );
        plan.choose_all(Choice::Replace);
        plan
    };
    let cancel = Cancel::new();
    let mut plan = bring("home/ada/a.md");
    plan.items.extend(bring("home/ada/b.md").items);
    let report = w.restorer().run(&w, &plan, &cancel, &mut |p| {
        if matches!(p, RestoreProgress::Placing { done: 0, .. }) {
            cancel.cancel();
        }
    });
    assert!(report.unwrap().canceled);
    assert_eq!(names(&bo), ["a.md"]);

    w.run(&bring("home/ada/b.md"));
    w.restorer().undo(true).unwrap();
    assert_eq!(names(&bo), ["a.md"]);
    assert_eq!(read(&bo.join("a.md")), "here");

    w.run(&bring("home/ada/b.md"));
    w.run(&bring("home/ada/c.md"));
    w.restorer().undo(true).unwrap();
    assert_eq!(names(&bo), ["a.md", "b.md"]);
}
