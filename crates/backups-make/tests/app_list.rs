//! The list of installed apps in a backup made with borg.

#![allow(clippy::disallowed_methods)]

mod common;

use std::fs;
use std::sync::Arc;

use backups_core::{Fixed, Location, RunLock, Secret};
use backups_fixture::{Fixture, PASSPHRASE};
use backups_import::Rule;
use backups_make::engine::Borg;
use backups_make::{World, tick};
use common::Rig;

#[test]
fn every_backup_has_the_list_and_nothing_else_from_beside_it() {
    let mut rig = Rig::new();
    let fixture = Fixture {
        dir: rig.temp.path().to_path_buf(),
    };
    let data = rig.folders.app.data.clone();
    fs::create_dir_all(&data).unwrap();
    fs::create_dir_all(fixture.live()).unwrap();
    fs::write(data.join("key-aaaaaaaa.txt"), "BORG_KEY made up").unwrap();
    let home = rig.folders.homes.home.clone();
    let documents = home.join("Documents");
    fs::create_dir_all(&documents).unwrap();
    fs::write(documents.join("letter.json"), "{}").unwrap();
    fs::write(documents.join("letter.txt"), "dear").unwrap();
    // Only one folder, and a rule that would leave the list out of any.
    let repo = Location::new(fixture.repo().to_str().unwrap());
    rig.edit(|set| {
        set.place.location = repo;
        set.roots = vec![documents.clone()];
        set.skip.rules = vec![Rule {
            text: "sh:**/*.json".into(),
            enabled: true,
        }];
    });

    let lock = RunLock::take(&rig.folders.state.0).unwrap().unwrap();
    let secret = Arc::new(Fixed(Secret::new(PASSPHRASE)));
    let env = vec![
        ("HOME".into(), home.clone().into()),
        ("BORG_BASE_DIR".into(), home.join("borg").into()),
        ("XDG_RUNTIME_DIR".into(), rig.temp.path().into()),
    ];
    let mut borg = Borg::new(rig.folders.clone(), secret, lock).with_env(env);
    let world = World {
        folders: rig.folders.clone(),
        sense: &rig.computer,
        stop: rig.stop.clone(),
    };
    let status = tick(&world, &mut borg);
    assert!(status.last_good.is_some(), "{status:?}");

    let repo = fixture.repo();
    let repo = repo.to_str().unwrap();
    let list = fixture.run(&["list", "--last", "1", "--format", "{archive}", repo]);
    let at = fixture.archive(String::from_utf8(list).unwrap().trim());
    let files = fixture.run(&["list", "--format", "{type}{path}{NL}", &at]);
    let files = String::from_utf8(files).unwrap();
    let stored = data.join("installed-apps.json");
    let stored = stored.to_str().unwrap().trim_start_matches('/');
    let files: Vec<&str> = files.lines().filter(|l| l.starts_with('-')).collect();
    let letter = documents.join("letter.txt");
    let letter = letter.to_str().unwrap().trim_start_matches('/');
    let mut expected = [format!("-{letter}"), format!("-{stored}")];
    expected.sort();
    let mut files = files;
    files.sort_unstable();
    assert_eq!(files, expected);
}
