mod common;

use std::fs;
use std::time::Duration;

use backups_core::RunLock;
use backups_plan::*;
use chrono::Utc;
use common::*;

fn running() -> Status {
    Status {
        tick: at("2027-03-10T14:00:00Z"),
        state: State::Running {
            step: Step::BackingUp,
            files: 12,
            new_bytes: 34,
            left: Some(Duration::from_secs(5)),
            read: 6,
            total: 7,
        },
        ..Status::default()
    }
}

#[test]
fn a_dead_run_is_not_running() {
    let temp = tempfile::tempdir().unwrap();
    let state = StateDir(temp.path().join("state"));
    assert_eq!(read_status(&state), Status::default());
    write_status(&state, &running()).unwrap();
    assert_eq!(read_status(&state).state, State::Idle);
    let lock = RunLock::take(&state.0).unwrap().unwrap();
    assert_eq!(read_status(&state), running());
    drop(lock);
    assert_eq!(read_status(&state).state, State::Idle);
    // A problem that a newer version wrote costs nothing else of the status.
    let newer = r#"{"tick":5,"trouble":{"what":{"Newer":1},"since":5}}"#;
    fs::write(state.0.join("status.json"), newer).unwrap();
    assert!(read_status(&state).trouble.is_some());
    fs::write(state.0.join("status.json"), "{half").unwrap();
    assert_eq!(read_status(&state), Status::default());
}

fn now() -> chrono::DateTime<Utc> {
    chrono::DateTime::from_timestamp(at("2027-03-10T14:00:00Z").secs(), 0).unwrap()
}

#[test]
fn the_note_has_all_that_opens_the_backups() {
    let key = new_key();
    let text = String::from_utf8(key.expose().to_vec()).unwrap();
    let groups: Vec<&str> = text.split('-').collect();
    assert_eq!(groups.len(), 8);
    assert!(groups.iter().all(|g| g.len() == 4));
    assert!(
        text.bytes()
            .all(|b| b"0123456789ABCDEFGHJKMNPQRSTVWXYZ-".contains(&b))
    );
    assert_ne!(new_key().expose(), key.expose());

    let note = recovery_note(&set(), &key, Some("BORG_KEY abc"));
    for part in [
        text.as_str(),
        "laptop",
        "/media/ada/usb/Backups-laptop",
        "BORG_KEY abc",
        "Bring files from an old computer",
    ] {
        assert!(note.contains(part), "{part}");
    }
    let mut disk = set();
    disk.place.disk = Some(Disk {
        uuid: "u".into(),
        label: "Field Disk".into(),
        folder: "/Backups-laptop".into(),
    });
    let note = recovery_note(&disk, &key, None);
    assert!(note.contains("Field Disk") && note.contains("/Backups-laptop"));
    assert!(!note.contains("BORG_KEY"));
}

#[test]
fn nothing_that_is_wrong_hides_another() {
    let early = at("2027-03-10T13:00:00Z");
    let mut status = Status::default();
    status.set_troubles(
        [
            Problem::Damaged("x".into()),
            Problem::Failed("y".into()),
            Problem::FolderGone("/srv/music".into()),
            Problem::FolderGone("/srv/photos".into()),
            Problem::FarFewer(archive(1, "a", "h", early).id),
        ]
        .map(|what| Trouble { what, since: early }),
    );
    let all = |status: &Status| -> Vec<String> {
        lines(status, now()).into_iter().map(|l| l.text).collect()
    };
    let (damaged, fewer) = (
        "These backups are damaged",
        "This backup has far fewer files than the last",
    );
    let gone = ["music is not there", "photos is not there"];
    assert_eq!(
        all(&status),
        [damaged, fewer, "Backup failed", gone[0], gone[1]]
    );
    // What a run ended with is of no interest while the next one waits.
    status.state = State::Waiting(Why::Power);
    assert_eq!(
        all(&status),
        [damaged, fewer, "Waiting for power", gone[0], gone[1]]
    );
}
