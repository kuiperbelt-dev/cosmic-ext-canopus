//! Chosen folders that are gone, empty, or links (docs/MAKING-BACKUPS.md, section 2).

mod common;

use std::path::PathBuf;

use backups_core::Time;
use backups_make::Op;
use backups_plan::*;
use common::*;

/// A computer with the chosen folders `Documents` and `Pictures`, one file in each.
fn two_folders() -> (Rig, PathBuf) {
    let mut rig = Rig::new();
    let home = rig.folders.homes.home.clone();
    let folders = ["Documents", "Pictures"].map(|name| home.join(name));
    for folder in &folders {
        std::fs::create_dir(folder).unwrap();
        std::fs::write(folder.join("file"), "x").unwrap();
    }
    rig.edit(|set| set.roots = folders.to_vec());
    (rig, folders[1].clone())
}

fn asked(rig: &Rig) -> Vec<PathBuf> {
    rig.fake.asked.as_ref().unwrap().roots.clone()
}

#[test]
fn a_chosen_link_gives_borg_what_it_points_to() {
    let (mut rig, pictures) = two_folders();
    let real = rig.temp.path().canonicalize().unwrap().join("elsewhere");
    std::fs::rename(&pictures, &real).unwrap();
    std::os::unix::fs::symlink(&real, &pictures).unwrap();
    let status = rig.tick();
    assert!(status.last_good.is_some());
    assert_eq!(asked(&rig), [rig.set.roots[0].clone(), real.clone()]);
    // A link to nothing is a folder that is gone, by the name the user knows.
    std::fs::rename(&real, real.with_extension("away")).unwrap();
    let status = rig.at(march(1, 8, 0));
    assert_eq!(rig.said(&status).unwrap(), "Pictures is not there");
    assert_eq!(asked(&rig), rig.set.roots[..1]);
}

#[test]
fn a_folder_that_is_gone_does_not_keep_the_others_back() {
    let (mut rig, pictures) = two_folders();
    std::fs::remove_dir_all(&pictures).unwrap();
    let status = rig.tick();
    assert_eq!(rig.said(&status).unwrap(), "Pictures is not there");
    assert_eq!(rig.ours().len(), 1);
    assert_eq!(status.last_good.unwrap().files, 1000);
    let since = Time::from_secs(march(1, 7, 0));
    let missing = Missing {
        folder: pictures.clone(),
        gone: true,
        disk: false,
        last: None,
        before: None,
        since,
    };
    assert_eq!(status.missing, [missing]);
    // Told once, for as long as it stays so, and again when it comes again.
    let told = |rig: &Rig| rig.computer.notices.borrow().clone();
    let notice = ("Canopus".to_string(), "Pictures is not there".to_string());
    assert_eq!(told(&rig), std::slice::from_ref(&notice));
    for day in 2..=5 {
        let status = rig.at(march(day, 8, 0));
        assert_eq!(rig.said(&status).unwrap(), "Pictures is not there");
        assert_eq!(status.missing[0].since, since);
    }
    assert_eq!(told(&rig).len(), 1);
    std::fs::create_dir(&pictures).unwrap();
    std::fs::write(pictures.join("file"), "x").unwrap();
    let status = rig.at(march(6, 8, 0));
    assert_eq!((rig.said(&status), status.missing), (None, vec![]));
    std::fs::remove_dir_all(&pictures).unwrap();
    rig.at(march(7, 8, 0));
    assert_eq!(told(&rig), [notice.clone(), notice]);
}

#[test]
fn an_emptied_folder_is_told_and_its_last_backups_stay() {
    let (mut rig, pictures) = two_folders();
    rig.edit(|set| {
        set.keep = Keep {
            hourly: 2,
            daily: 0,
            weekly: 0,
            monthly: 0,
            ..Keep::STANDARD
        };
    });
    for hour in 7..=12 {
        rig.at(march(1, hour, 0));
    }
    std::fs::remove_file(pictures.join("file")).unwrap();
    let status = rig.at(march(1, 13, 0));
    let said = "Pictures has no files. The backup of Mar 1 has them";
    assert_eq!(rig.said(&status).unwrap(), said);
    assert_eq!(rig.computer.notices.borrow().len(), 1);
    let last: Vec<String> = [10, 11, 12].map(|h| rig.name(march(1, h, 0))).into();
    for day in 2..=60 {
        rig.at(march(1, 7, 0) + day * DAY);
    }
    let ours = rig.ours();
    assert_eq!(ours[..3], last, "what the rule had kept then");
    assert_eq!(ours.len(), 6, "and the newest three");
    // The window says the same as the runner.
    let status = read_status(&rig.folders.state);
    let full: Vec<_> = rig.fake.archives.clone();
    let plan = plan(&rig.set.keep, &full, &status.last_with(), &chrono::Local);
    assert!(plan.remove.is_empty());

    // "That is right": they go by the rule again.
    let last = status.missing[0].last.unwrap();
    rig.edit(|set| set.empty_ok.push((pictures.clone(), last)));
    let status = rig.later(DAY);
    assert_eq!((rig.said(&status), status.missing), (None, vec![]));
    assert_eq!(rig.ours().len(), 3);
    // Files and none again is another question.
    std::fs::write(pictures.join("file"), "x").unwrap();
    rig.later(DAY);
    std::fs::remove_file(pictures.join("file")).unwrap();
    let status = rig.later(DAY);
    assert_eq!(status.missing.len(), 1);
}

#[test]
fn a_folder_that_is_emptied_while_borg_reads_is_not_taken_for_backed_up() {
    let (mut rig, pictures) = two_folders();
    rig.tick();
    let file = pictures.join("file");
    rig.fake.during_create = Some(Box::new(move || {
        let _ = std::fs::remove_file(&file);
    }));
    let status = rig.at(march(1, 8, 0));
    assert_eq!(
        status.missing[0].last,
        Some(Time::from_secs(march(1, 7, 0)))
    );
}

#[test]
fn no_file_at_all_is_no_backup() {
    // An empty home on the first day.
    let mut rig = Rig::new();
    std::fs::remove_file(rig.set.roots[0].join("letter")).unwrap();
    let status = rig.tick();
    assert_eq!(rig.said(&status).unwrap(), "No folders are chosen");
    assert_eq!(status.last_good, None);
    assert_eq!(rig.fake.count(Op::Create), 0);
    // A rule that leaves out all there is.
    let mut rig = Rig::new();
    let (text, enabled) = ("*/letter".to_string(), true);
    rig.edit(|set| set.skip.rules = vec![backups_import::Rule { text, enabled }]);
    let status = rig.tick();
    assert_eq!(rig.said(&status).unwrap(), "No folders are chosen");
    assert_eq!(rig.fake.count(Op::Create), 0);

    // Borg read none after all.
    let mut rig = Rig::new();
    rig.fake.files = 0;
    let status = rig.tick();
    assert_eq!(rig.said(&status).unwrap(), "No folders are chosen");
    assert_eq!(status.last_good, None);
    let empty = rig.name(march(1, 7, 0));
    assert_eq!(rig.ours(), [empty]);
    // It goes once there is a real one, as a checkpoint does.
    rig.fake.files = 10;
    rig.at(march(1, 8, 0));
    assert_eq!(rig.ours(), [rig.name(march(1, 8, 0))]);
    // An empty one never stands for a good one.
    rig.fake.files = 0;
    let status = rig.at(march(2, 9, 0));
    assert_eq!(status.last_good.unwrap().files, 10);
}

/// A home with a disk of its own mounted at `Media` in it.
fn inner_disk() -> (Rig, PathBuf) {
    let mut rig = Rig::new();
    rig.edit(|set| {
        set.keep = Keep {
            hourly: 2,
            daily: 0,
            weekly: 0,
            monthly: 0,
            ..Keep::STANDARD
        }
    });
    let media = rig.set.roots[0].join("Media");
    std::fs::create_dir(&media).unwrap();
    std::fs::write(media.join("film"), "x").unwrap();
    rig.plug(&media);
    rig.computer.mounts.borrow_mut().always = vec![media.clone()];
    (rig, media)
}

/// Takes the disk out of its folder; `fstab` still has it.
fn away(rig: &Rig, media: &std::path::Path) {
    rig.computer.mounts.borrow_mut().list.clear();
    std::fs::remove_file(media.join("film")).unwrap();
}

#[test]
fn a_disk_inside_a_chosen_folder_that_is_gone_is_told_and_its_backups_stay() {
    let (mut rig, media) = inner_disk();
    for hour in 7..=12 {
        rig.at(march(1, hour, 0));
    }
    away(&rig, &media);
    // Something wrote into the folder below.
    std::fs::write(media.join("stray"), "x").unwrap();
    let said = "The disk of Media is not there. The backup of Mar 1 has its files";
    for day in 2..=60 {
        let status = rig.at(march(1, 7, 0) + day * DAY);
        assert_eq!(rig.said(&status).unwrap(), said);
    }
    let last: Vec<String> = [10, 11, 12].map(|h| rig.name(march(1, h, 0))).into();
    assert_eq!(rig.ours()[..3], last, "what the rule had kept then");
    assert_eq!(rig.computer.notices.borrow().len(), 1);
    // A lost state changes nothing.
    std::fs::remove_file(rig.folders.app.data.join("state.json")).unwrap();
    std::fs::remove_file(rig.folders.state.0.join("status.json")).unwrap();
    let status = rig.later(DAY);
    assert_eq!(rig.said(&status).unwrap(), said);
    // It is back.
    rig.plug(&media);
    std::fs::write(media.join("film"), "x").unwrap();
    let status = rig.later(DAY);
    assert_eq!((rig.said(&status), status.missing), (None, vec![]));
}

#[test]
fn with_every_folder_missing_no_backup_is_made_and_that_is_said_first() {
    let mut rig = Rig::new();
    rig.tick();
    let root = rig.set.roots[0].clone();
    std::fs::rename(&root, root.with_extension("away")).unwrap();
    let status = rig.at(march(1, 8, 0));
    let name = root.file_name().unwrap().to_str().unwrap();
    let said = rig.all_said(&status);
    assert_eq!(
        said,
        [
            "No folders are chosen".to_string(),
            format!("{name} is not there")
        ]
    );
    assert_eq!(rig.fake.count(Op::Create), 1);
}
