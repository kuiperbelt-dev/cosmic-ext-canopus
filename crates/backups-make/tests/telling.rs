//! Nothing goes wrong for long without a word: when the settings or the state cannot be read, when no backup was ever
//! made, when the runner is killed, and when nothing can be checked.

mod common;

use std::fs;

use backups_core::{Error, RepositoryId, Time};
use backups_make::Op;
use backups_plan::*;
use common::*;

fn told(rig: &Rig) -> Vec<(String, String)> {
    rig.computer.notices.borrow().clone()
}

#[test]
fn files_of_ours_that_cannot_be_read_are_told_and_nothing_is_forgotten() {
    let settings = |rig: &Rig| rig.folders.settings();
    let state = |rig: &Rig| rig.folders.app.data.join("state.json");
    type FileOf = fn(&Rig) -> std::path::PathBuf;
    let files: [(FileOf, &str); 2] = [
        (settings, "The settings of Canopus cannot be used"),
        (state, "Backup failed"),
    ];
    for (file, said) in files {
        let mut rig = Rig::new();
        let good = rig.tick().last_good;
        assert!(good.is_some());
        let text = fs::read(file(&rig)).unwrap();
        fs::write(file(&rig), &text[..text.len() / 2]).unwrap();
        let status = rig.at(march(2, 8, 0));
        assert_eq!(rig.said(&status).unwrap(), said);
        assert_eq!(status.last_good, good);
        assert_eq!(told(&rig), [("Canopus".to_string(), said.to_string())]);
        // Once a day.
        rig.ticks(23 * HOUR);
        assert_eq!(told(&rig).len(), 1);
        let status = rig.later(HOUR);
        assert_eq!(told(&rig).len(), 2);
        let since = Time::from_secs(march(2, 8, 0));
        assert_eq!(status.trouble.unwrap().since, since);
        fs::write(file(&rig), &text).unwrap();
        let status = rig.later(5 * MINUTE);
        assert_eq!(rig.said(&status), None);
    }
}

#[test]
fn a_first_backup_that_never_succeeds_is_told() {
    let mut rig = Rig::new();
    rig.fake.down = true;
    rig.ticks(3 * HOUR);
    assert_eq!(told(&rig), []);
    rig.ticks(2 * HOUR);
    let notices = told(&rig);
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].0, "No backup yet");
    assert!(notices[0].1.starts_with("The server does not answer"));
}

/// What a runner that is killed in `create` leaves: the state as it was then.
fn killed(rig: &mut Rig) {
    let file = rig.folders.app.data.join("state.json");
    let copy = file.with_extension("copy");
    let (from, to) = (file.clone(), copy.clone());
    rig.fake.during_create = Some(Box::new(move || {
        fs::copy(&from, &to).unwrap();
    }));
    let history = rig.folders.state.0.join("history.jsonl");
    let lines = fs::read(&history);
    let archives = rig.fake.archives.clone();
    let creates = rig.fake.count(Op::Create);
    let notices = rig.computer.notices.borrow().len();
    rig.tick();
    if rig.fake.count(Op::Create) == creates {
        return;
    }
    fs::rename(copy, file).unwrap();
    let _ = fs::remove_file(&history);
    if let Ok(lines) = lines {
        fs::write(&history, lines).unwrap();
    }
    rig.fake.archives = archives;
    rig.computer.notices.borrow_mut().truncate(notices.max(1));
}

#[test]
fn a_runner_that_is_killed_every_time_is_told() {
    let mut rig = Rig::new();
    let end = march(1, 14, 0);
    while rig.computer.now.get() < end {
        killed(&mut rig);
        rig.computer.now.set(rig.computer.now.get() + 5 * MINUTE);
    }
    let codes = fs::read_to_string(rig.folders.state.0.join("history.jsonl")).unwrap();
    assert!(codes.lines().count() >= 3);
    assert!(codes.lines().all(|l| l.contains("\"cut-off\"")), "{codes}");
    // Not every five minutes: the waits grow as for any failure.
    assert!(
        rig.fake.count(Op::Create) < 14,
        "{}",
        rig.fake.count(Op::Create)
    );
    assert_eq!(
        told(&rig)[0],
        ("No backup yet".into(), "Backup failed".into())
    );
    // A run that ends by itself ends it.
    rig.fake.during_create = None;
    let status = rig.later(HOUR);
    assert_eq!(rig.said(&status), None);
    assert!(status.last_good.is_some());
}

#[test]
fn a_restore_test_without_files_is_no_passed_test() {
    let mut rig = Rig::new();
    let tested = rig.tick().tested;
    assert_eq!(tested.as_ref().unwrap().files, 20);
    rig.fake.tested = 0;
    let status = rig.at(march(9, 7, 0));
    assert_eq!(status.tested, tested);
    let tests = rig.fake.count(Op::Test);
    rig.at(march(9, 8, 0));
    assert_eq!(rig.fake.count(Op::Test), tests, "not at every run");
}

#[test]
fn a_lost_state_makes_no_second_repository_and_forgets_no_warning() {
    let mut rig = Rig::new();
    let damage = Error::Damaged { detail: "x".into() };
    rig.fake.fail.push_back((Op::Check, damage));
    rig.tick();
    rig.fake.files = 10;
    let status = rig.at(march(1, 8, 0));
    assert_eq!(status.held, [Held::Damaged, Held::FarFewer]);
    fs::remove_file(rig.folders.app.data.join("state.json")).unwrap();
    let status = rig.at(march(1, 9, 0));
    assert_eq!(status.held, [Held::Damaged, Held::FarFewer]);
    fs::remove_file(rig.folders.app.data.join("state.json")).unwrap();
    rig.fake.id = None;
    let not_yours = "These are not your backups".to_string();
    let status = rig.at(march(1, 10, 0));
    assert!(rig.all_said(&status).contains(&not_yours));
    assert_eq!(rig.fake.id, None, "none was made");
    // Another one at the place is not taken for ours either.
    rig.fake.id = Some(RepositoryId("another".into()));
    fs::remove_file(rig.folders.app.data.join("state.json")).unwrap();
    let creates = rig.fake.count(Op::Create);
    let status = rig.at(march(1, 12, 0));
    assert!(rig.all_said(&status).contains(&not_yours));
    assert_eq!(rig.fake.count(Op::Create), creates);
}

#[test]
fn a_repository_that_was_there_before_is_never_made() {
    let mut rig = Rig::new();
    rig.edit(|set| set.made = true);
    let status = rig.tick();
    assert_eq!(rig.said(&status).unwrap(), "These are not your backups");
    assert_eq!(rig.fake.id, None);
}

#[test]
fn our_own_stopped_backups_are_not_another_programs() {
    let mut rig = Rig::new();
    rig.tick();
    let folder = rig.folders.homes.data.join("Vorta");
    fs::create_dir_all(&folder).unwrap();
    fs::write(folder.join("settings.db"), "not a database").unwrap();
    for minute in [10, 20, 30] {
        let time = march(1, 7, minute);
        let name = format!("{}.checkpoint", rig.name(time));
        rig.fake.add(&name, "laptop", Time::from_secs(time));
    }
    let status = rig.at(march(1, 8, 0));
    assert_eq!(status.state, State::Idle);
    assert_eq!(rig.ours().len(), 2);
}

#[test]
fn settings_that_are_gone_are_told() {
    let mut rig = Rig::new();
    // Nothing was ever set up.
    fs::remove_file(rig.folders.settings()).unwrap();
    assert_eq!(rig.tick(), Status::default());
    assert!(rig.computer.notices.borrow().is_empty());

    rig.edit(|_| {});
    let good = rig.tick().last_good;
    let said = "The settings of Canopus cannot be used";
    let known = [
        rig.folders.state.0.join("status.json"),
        rig.folders.app.data.join("state.json"),
        rig.folders.config.join("made.json"),
    ];
    // Any one of the three is enough.
    for keep in &known {
        let texts = known.clone().map(|file| fs::read(file).unwrap());
        let settings = fs::read(rig.folders.settings()).unwrap();
        for file in known.iter().filter(|f| *f != keep) {
            fs::remove_file(file).unwrap();
        }
        fs::remove_file(rig.folders.settings()).unwrap();
        rig.computer.notices.borrow_mut().clear();
        let status = rig.later(DAY);
        assert_eq!(rig.said(&status).unwrap(), said, "{keep:?}");
        assert_eq!(rig.computer.notices.borrow().len(), 1);
        for (file, text) in known.iter().zip(texts) {
            fs::write(file, text).unwrap();
        }
        fs::write(rig.folders.settings(), settings).unwrap();
    }
    fs::remove_file(rig.folders.settings()).unwrap();
    assert_eq!(rig.later(DAY).last_good, good);
    // A file that names no set was written on purpose.
    let none = Settings {
        version: 1,
        sets: vec![],
    };
    none.save(&rig.folders.settings()).unwrap();
    assert_eq!(rig.later(DAY), Status::default());
}
