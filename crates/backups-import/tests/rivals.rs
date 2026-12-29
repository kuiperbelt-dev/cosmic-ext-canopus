//! Other backup programs, told from made-up settings, timers and processes.

mod common;

use std::fs;
use std::path::Path;

use backups_core::Location;
use backups_import::{Program, Rival, rivals};
use common::*;

fn write(path: &Path, text: impl AsRef<[u8]>) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A process with this command line, in the made-up `/proc`.
fn process(t: &Temp, pid: u32, words: &[&str]) {
    let line: String = words.iter().map(|w| format!("{w}\0")).collect();
    write(&t.homes.root.join(format!("proc/{pid}/cmdline")), line);
}

fn one(found: Vec<Rival>) -> (Program, Vec<String>, Option<String>) {
    let [rival] = &found[..] else {
        panic!("{found:?}");
    };
    let places = rival.places.iter().map(|p| p.url.clone()).collect();
    (rival.program, places, rival.to.clone())
}

#[test]
fn pika_with_a_schedule_is_told_by_its_repository() {
    let t = temp();
    let file = t.homes.config.join("pika-backup/backup.json");
    let backup = |enabled: bool| {
        format!(
            r#"[{{"config_version":2,"title":"","repo":{{"type":"Local","path":"borg","mount_path":"/media/ada/Archive",
                "mount_name":"Archive"}},"schedule":{{"enabled":{enabled},"frequency":"Hourly"}}}}]"#
        )
    };
    write(&file, backup(true));
    // Settings that were left behind back nothing up.
    assert_eq!(rivals(&t.homes), []);
    write(&t.homes.root.join("usr/bin/pika-backup"), "");
    assert_eq!(
        one(rivals(&t.homes)),
        (
            Program::Pika,
            vec!["/media/ada/Archive/borg".into()],
            Some("Archive".into())
        )
    );
    write(&file, backup(false));
    assert_eq!(rivals(&t.homes), []);
}

#[test]
fn deja_dup_is_told_by_its_periodic_setting_in_dconf() {
    let t = temp();
    // Made with `dconf compile`: periodic=true, backend='drive', drive/name='Field Disk'.
    write(
        &t.homes.config.join("dconf/user"),
        include_bytes!("data/dconf-user"),
    );
    write(&t.homes.root.join("usr/bin/deja-dup"), "");
    assert_eq!(
        one(rivals(&t.homes)),
        (Program::DejaDup, vec![], Some("Field Disk".into()))
    );
}

#[test]
fn borgmatic_is_told_by_its_timer_and_its_repositories() {
    let t = temp();
    let config = "# made up\nsource_directories:\n    - /home\n\nrepositories:\n    - path: ssh://ada@nas/./borg\n      \
                  label: nas\n    - path: \"/mnt/shelf/borg\" # the shelf\n\nkeep_daily: 7\n";
    write(&t.homes.root.join("etc/borgmatic/config.yaml"), config);
    // Without a timer it runs only by hand.
    assert_eq!(rivals(&t.homes), []);
    write(
        &t.homes
            .root
            .join("etc/systemd/system/timers.target.wants/borgmatic.timer"),
        "",
    );
    assert_eq!(
        one(rivals(&t.homes)),
        (
            Program::Borgmatic,
            vec!["ssh://ada@nas/./borg".into(), "/mnt/shelf/borg".into()],
            Some("nas".into())
        )
    );
}

#[test]
fn vorta_backs_up_by_itself_only_while_it_runs() {
    let t = temp();
    fs::create_dir_all(&t.homes.home).unwrap();
    database(&t.homes.data.join("Vorta"), "");
    fs::create_dir_all(t.homes.root.join("proc")).unwrap();
    assert_eq!(rivals(&t.homes), []);
    process(&t, 3, &["vorta"]);
    let found = rivals(&t.homes);
    assert_eq!(found[0].program, Program::Vorta);
    assert!(
        found[0].places.iter().any(|p: &Location| !p.url.is_empty()),
        "{found:?}"
    );
}
