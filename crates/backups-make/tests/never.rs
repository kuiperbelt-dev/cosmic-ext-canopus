//! What must never happen (docs/MAKING-BACKUPS.md, section 3), as far as the runner decides it.

mod common;

use std::fs;

use backups_core::{Error, Location, Time};
use backups_make::Op;
use backups_plan::*;
use common::*;

#[test]
fn a_first_backup_is_made_and_told_as_good() {
    let mut rig = Rig::new();
    let home = rig.set.roots[0].clone();
    let repository = home.join("Backups-laptop");
    rig.edit(|set| set.place.location = Location::new(repository.to_str().unwrap()));
    // Work in git below a folder that is skipped.
    let clone = home.join(".cache/clone");
    fs::create_dir_all(clone.join(".git")).unwrap();
    rig.fake.unread = vec!["home/ada/secret".into()];
    let status = rig.tick();
    assert_eq!(rig.ours(), [rig.name(march(1, 7, 0))]);
    let good = status.last_good.clone().unwrap();
    assert_eq!(good.time, Time::from_secs(march(1, 7, 0)));
    assert_eq!((good.files, good.unread), (1000, 1));
    let listed = Unread::load(&rig.folders.state).unwrap();
    assert_eq!(listed.paths, rig.fake.unread);
    assert_eq!(status.state, State::Idle);
    assert_eq!(status.trouble, None);
    assert_eq!(status.next, Some(Time::from_secs(march(1, 8, 0))));
    assert_eq!(read_status(&rig.folders.state), status);
    let key = rig
        .folders
        .app
        .data
        .join(format!("key-{}.txt", rig.set.id.0));
    assert_eq!(fs::read_to_string(key).unwrap(), "BORG_KEY made up");
    let asked = rig.fake.asked.as_ref().unwrap();
    assert_eq!(asked.compression, "zstd,3");
    assert!(asked.exclude_caches);
    assert_eq!(asked.if_present, ["pyvenv.cfg"]);
    assert_eq!(asked.roots, [home, clone]);
    let itself = format!("pp:{}", &repository.to_str().unwrap()[1..]);
    assert!(asked.rules.contains(&itself.into_bytes()));
}

#[test]
fn broken_settings_start_nothing() {
    for text in ["{", r#"{"version":9,"sets":[]}"#] {
        let mut rig = Rig::new();
        fs::write(rig.folders.settings(), text).unwrap();
        let status = rig.tick();
        assert!(rig.fake.calls.is_empty());
        assert_eq!(
            rig.said(&status).unwrap(),
            "The settings of Canopus cannot be used"
        );
        assert_eq!(fs::read_to_string(rig.folders.settings()).unwrap(), text);
    }
}

#[test]
fn no_archive_in_the_list_is_no_backup() {
    let mut rig = Rig::new();
    rig.fake.loses_archive = true;
    let status = rig.tick();
    assert_eq!(status.last_good, None);
    assert_eq!(rig.said(&status).unwrap(), "Backup failed");
}

#[test]
fn killed_after_create_is_not_good() {
    // The run ends between `create` and the list that would show the archive.
    let mut rig = Rig::new();
    rig.fake.fail.push_back((
        Op::List,
        Error::Borg {
            code: None,
            message: "killed".into(),
        },
    ));
    let status = rig.tick();
    assert_eq!(rig.fake.count(Op::Create), 1);
    assert_eq!(status.last_good, None);
    assert_eq!(rig.fake.count(Op::Remove), 0);
}

#[test]
fn a_stopped_run_is_not_good() {
    let mut rig = Rig::new();
    rig.fake.leaves_checkpoint = true;
    let status = rig.tick();
    assert_eq!(status.last_good, None);
    // Sleep or logout: nothing to say, and it goes on at the next tick.
    assert_eq!(rig.said(&status), None);
    rig.later(5 * MINUTE);
    assert_eq!(rig.fake.count(Op::Create), 2);

    // Stop: said, and not at once again.
    let mut rig = Rig::new();
    rig.fake.leaves_checkpoint = true;
    let state = rig.folders.state.clone();
    rig.fake.during_create = Some(Box::new(move || ask_stop(&state).unwrap()));
    let status = rig.tick();
    assert_eq!(rig.said(&status).unwrap(), "Backup stopped");
    rig.later(5 * MINUTE);
    assert_eq!(rig.fake.count(Op::Create), 1);
}

#[test]
fn an_emptied_home_folder_removes_nothing() {
    let mut rig = Rig::new();
    rig.edit(|set| {
        set.keep = Keep {
            hourly: 2,
            daily: 0,
            weekly: 0,
            monthly: 0,
            ..Keep::STANDARD
        };
        set.keep_confirmed = Some(set.keep);
    });
    for hour in 7..=12 {
        rig.at(march(1, hour, 0));
    }
    rig.fake.files = 400;
    let status = rig.at(march(2, 7, 0));
    assert_eq!(
        rig.said(&status).unwrap(),
        "This backup has far fewer files than the last"
    );
    assert!(status.last_good.is_some(), "the backup is kept");
    let removed = rig.fake.count(Op::Remove);
    // Days go by without an answer. Most of the few files that were left is not most of what there was.
    rig.fake.files = 150;
    rig.at(march(2, 8, 0));
    rig.fake.files = 210;
    for day in 3..=5 {
        let status = rig.at(march(day, 7, 0));
        assert_eq!(
            rig.said(&status).unwrap(),
            "This backup has far fewer files than the last"
        );
    }
    assert_eq!(rig.fake.count(Op::Remove), removed);
    // "That is right".
    let low = rig
        .fake
        .archives
        .iter()
        .find(|a| a.name == rig.name(march(2, 8, 0)))
        .unwrap()
        .id;
    rig.edit(|set| set.fewer_ok = Some(low));
    let status = rig.at(march(6, 7, 0));
    assert_eq!(rig.said(&status), None);
    assert_eq!(rig.fake.count(Op::Remove), removed + 1);
}

#[test]
fn vorta_switched_on_again_holds_the_run() {
    let mut rig = Rig::new();
    let folder = rig.folders.homes.data.join("Vorta");
    vorta::database(
        &folder,
        "UPDATE repomodel SET url = 'ada@nas:borg' WHERE id = 1;",
    );
    let status = rig.tick();
    assert_eq!(status.state, State::Held(backups_import::Program::Vorta));
    assert!(rig.fake.calls.is_empty());
    assert_eq!(
        rig.said(&status).unwrap(),
        "Vorta uses the same backups. In Vorta: Schedule, then Manual only"
    );
    // Even "Back up now" does not.
    rig.now();
    assert!(rig.fake.calls.is_empty());

    fs::remove_file(folder.join("settings.db")).unwrap();
    vorta::database(
        &folder,
        "UPDATE repomodel SET url = 'ada@nas:borg' WHERE id = 1;
         UPDATE backupprofilemodel SET schedule_mode = 'off';",
    );
    let status = rig.later(5 * MINUTE);
    assert_eq!(status.state, State::Idle);
    assert_eq!(rig.fake.count(Op::Create), 1);
}

#[path = "../../backups-import/tests/common/mod.rs"]
mod vorta;

#[test]
fn a_run_waits_while_pika_backs_up_to_the_same_place() {
    let mut rig = Rig::new();
    let homes = rig.folders.homes.clone();
    let write = |path: std::path::PathBuf, text: &str| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write(homes.root.join("usr/bin/pika-backup"), "");
    write(
        homes.config.join("pika-backup/backup.json"),
        r#"[{"repo":{"type":"Remote","uri":"ada@nas:borg"},"schedule":{"enabled":true}}]"#,
    );
    let status = rig.now();
    assert_eq!(status.state, State::Held(backups_import::Program::Pika));
    assert_eq!(rig.fake.count(Op::Create), 0);
}

#[test]
fn nothing_the_user_asked_for_goes_while_the_backups_are_damaged() {
    let mut rig = Rig::new();
    let damage = Error::Damaged {
        detail: "made up".into(),
    };
    rig.fake.fail.push_back((Op::Check, damage));
    rig.tick();
    rig.later(HOUR);
    let oldest = rig.fake.archives[0].id;
    rig.edit(|set| set.unwanted = vec![oldest]);
    let status = rig.later(5 * MINUTE);
    assert_eq!(rig.ours().len(), 2);
    assert!(status.deleted.is_empty());
}

#[test]
fn a_backup_taken_back_while_the_runner_waits_stays() {
    let mut rig = Rig::new();
    rig.tick();
    rig.later(HOUR);
    let oldest = rig.fake.archives[0].id;
    let file = rig.folders.settings();
    let without = std::fs::read(&file).unwrap();
    rig.edit(|set| set.unwanted = vec![oldest]);
    rig.fake.during_list = Some(Box::new(move || std::fs::write(&file, &without).unwrap()));
    rig.later(5 * MINUTE);
    assert_eq!(rig.ours().len(), 2);
}
