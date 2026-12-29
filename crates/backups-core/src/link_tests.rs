use std::fs;

use backups_fixture::{Fixture, PASSPHRASE};

use super::*;
use crate::giving_way::GivingWay;
use crate::{AppDirs, Fixed, Location, Secret};

fn opening() -> serde_json::Value {
    json!({"op": "open", "lock_wait": 1, "fresh": true, "budget": 0.3, "gap": 0.3})
}

/// Asks until the lock is taken: too soon after a release, the helper says to wait.
fn open(helper: &mut Helper) {
    loop {
        let Ok((head, _)) = helper.ask(&opening(), b"") else {
            panic!("not opened")
        };
        let Some(wait) = head["wait"].as_f64() else {
            break;
        };
        std::thread::sleep(Duration::from_secs_f64(wait));
    }
}

fn link(fixture: &Fixture, app: &std::path::Path) -> Link {
    let home = fixture.dir.join("home");
    let env = vec![
        ("HOME".into(), home.clone().into()),
        ("BORG_BASE_DIR".into(), home.join("borg").into()),
    ];
    let location = Location::new(fixture.repo().to_str().unwrap());
    let exec = Exec::new(location, AppDirs::below(app), env);
    Link::new(
        exec,
        Arc::new(Fixed(Secret::new(PASSPHRASE))),
        Arc::new(GivingWay::new(None)),
    )
}

/// An app that is stopped, or only slow, in the middle of an answer.
#[test]
fn an_app_that_stops_reading_does_not_keep_the_lock() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::copy(&temp.path().join("fixture"));
    let link = link(&fixture, &temp.path().join("app"));
    let wait = Wait {
        cancel: &Cancel::new(),
        at_most: None,
        notice: &|_| {},
        long: false,
    };
    let newest = link.archives(&wait).unwrap().1.pop().unwrap().id;
    let piece = link.archive(newest, &wait).unwrap().items[0];
    let whole = link.fetch(&[piece], &wait).unwrap().remove(0);
    let count = 5_000_000 / whole.len();
    let ids = vec![ArchiveId(piece).to_string(); count];

    let mut state = link.lock();
    let Ok(helper) = link.helper(&mut state) else {
        panic!("no helper")
    };
    open(helper);
    let request = json!({"op": "fetch", "ids": ids}).to_string() + "\n";
    helper
        .input
        .as_mut()
        .unwrap()
        .write_all(request.as_bytes())
        .unwrap();
    // Borg gives up after one second, and `backup` panics then.
    fixture.backup("while-it-is-stopped", "2027-06-01T00:00:00");
    let roster = fs::read_to_string(fixture.repo().join("lock.roster")).unwrap_or_default();
    assert!(!roster.contains("[["), "{roster}");
    for n in 0..count {
        let Ok((_, data)) = helper.answer() else {
            panic!("answer {n} is missing")
        };
        assert!(data == whole, "answer {n}");
    }
}

#[test]
fn the_end_of_a_backup_is_the_one_borg_tells() {
    let temp = tempfile::tempdir().unwrap();
    let fixture = Fixture::copy(&temp.path().join("fixture"));
    let link = link(&fixture, &temp.path().join("app"));
    let wait = Wait {
        cancel: &Cancel::new(),
        at_most: None,
        notice: &|_| {},
        long: false,
    };
    let newest = link.archives(&wait).unwrap().1.pop().unwrap();
    let end = link.archive(newest.id, &wait).unwrap().end;
    let name = format!("{}::{}", fixture.repo().display(), newest.name);
    // `borg info` does not tell it in borg 1.4: the archive's own record does.
    let dump = temp.path().join("dump.json");
    let done = fixture
        .command("borg")
        .args(["debug", "dump-archive", &name, dump.to_str().unwrap()])
        .status()
        .unwrap();
    assert!(done.success());
    let dump = fs::read_to_string(dump).unwrap();
    let line = dump.lines().find(|l| l.contains("\"time_end\"")).unwrap();
    let borgs = crate::command::iso_time(line.split('"').nth(3).unwrap());
    assert!(end.is_some_and(|e| e > newest.time));
    assert_eq!(end, borgs);
}
