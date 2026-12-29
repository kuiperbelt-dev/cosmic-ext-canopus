//! What the window and the popup say of made-up status files.

use backups_core::{ArchiveId, BackupPath, Location, RunLock, Time};
use backups_plan::{
    Good, Maker, Place, Problem, Schedule, Set, SetId, StateDir, Status, Trouble, read_status,
    write_status,
};
use cosmic_ext_canopus::model::*;
use cosmic_ext_canopus::settings::Settings;
use cosmic_ext_canopus::summary::Mood;

/// March 10, 2027, 15:00 UTC.
const NOW: Time = Time(1_804_690_800_000_000_000);

fn days(n: i64) -> Time {
    Time::from_secs(NOW.secs() - n * 86400)
}

fn set(schedule: Schedule, maker: Maker) -> Set {
    let place = Place {
        location: Location::new("/made/up/Backups-tern"),
        disk: None,
        on: None,
    };
    let mut set = Set::new(
        place,
        vec!["/home/ada".into()],
        "machine".into(),
        "tern".into(),
    );
    set.id = SetId("abcd1234".into());
    set.key_saved = true;
    set.schedule = schedule;
    set.maker = maker;
    set
}

fn good(age: i64) -> Option<Good> {
    Some(Good {
        time: days(age),
        archive: ArchiveId([1; 32]),
        files: 100,
        unread: 2,
        unread_folders: 0,
        took: None,
        size: Some((1_200_000_000_000, 264_000_000)),
    })
}

/// A status whose runner looked just now, with a backup `age` days old.
fn looked(age: Option<i64>) -> Status {
    Status {
        tick: NOW,
        last_good: age.and_then(good),
        ..Status::default()
    }
}

/// The status as it comes back from its file, with the run's lock held while it says that one runs.
fn filed(status: &Status) -> Status {
    let temp = tempfile::tempdir().unwrap();
    let state = StateDir(temp.path().to_owned());
    write_status(&state, status).unwrap();
    let _lock = RunLock::take(&state.0).unwrap().unwrap();
    read_status(&state)
}

fn model(set: Set, status: &Status, theirs_on: Option<bool>, theirs_last: Option<Time>) -> Model {
    let mut model = Model::new(Settings::default(), BackupPath::from("home/ada"), NOW)
        .with_set(Some(set), false);
    model.start();
    model.update(Msg::Backups(BackupsMsg::Status {
        status: Box::new(filed(status)),
        theirs_on,
        theirs_last,
        theirs_every: None,
        free: None,
        unread: Vec::new(),
    }));
    model
}

fn ours(schedule: Schedule, status: &Status) -> Overview {
    model(set(schedule, Maker::Us), status, Some(false), None).overview()
}

#[test]
fn a_timer_that_stopped_is_noticed_without_a_next_time() {
    let status = Status {
        tick: days(31),
        ..looked(Some(31))
    };
    let view = ours(Schedule::Hourly, &status);
    assert_eq!(view.title, "Backups are not running");
    assert_eq!(view.main, Some(Act::TurnOn));
    // By hand there is no timer.
    let by_hand = ours(Schedule::Manual, &status);
    assert_eq!(by_hand.title, "Last backup: 31 days ago");
}

#[test]
fn what_is_not_backed_up_is_told() {
    let view = ours(Schedule::Hourly, &looked(Some(0)));
    assert_eq!(view.unread, 2);
    for what in [Problem::Stopped, Problem::ServerAway { tries: 5 }] {
        let status = Status {
            trouble: Some(Trouble { what, since: NOW }),
            ..looked(None)
        };
        let view = ours(Schedule::Hourly, &status);
        assert_eq!(view.title, "Not backed up yet");
        assert_eq!(view.mood, Mood::NeedsYou);
    }
}
