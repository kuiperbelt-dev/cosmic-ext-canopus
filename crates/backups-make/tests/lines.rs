//! Every line of section 2 that the user sees, reached from a result of the engine or from the computer.

mod common;

use backups_core::{Error, Time};
use backups_make::Op;
use backups_plan::*;
use common::*;

fn failing(op: Op, error: Error) -> (Rig, Status) {
    let mut rig = Rig::new();
    rig.fake.fail.push_back((op, error));
    let status = rig.tick();
    (rig, status)
}

fn borg() -> Error {
    Error::Borg {
        code: Some(2),
        message: "made up".into(),
    }
}

#[test]
fn errors_of_the_engine() {
    let detail = || "made up".to_string();
    for (error, said) in [
        (
            Error::ServerRefused { detail: detail() },
            "The server does not let this computer in",
        ),
        (
            Error::ServerUnknown { detail: detail() },
            "The server\u{2019}s identity could not be checked",
        ),
        (Error::Busy, "Another program is using the backups"),
        (
            Error::PassphraseWrong,
            "The saved recovery key does not open these backups",
        ),
        (
            Error::NotTrusted { detail: detail() },
            "These are not your backups",
        ),
        (
            Error::Damaged { detail: detail() },
            "These backups are damaged",
        ),
        (
            Error::BorgUnsupported {
                version: "1.2".into(),
            },
            "A part of Canopus is missing",
        ),
        (
            Error::PassphraseUnavailable { detail: detail() },
            "Waiting for saved passwords to be unlocked",
        ),
        (
            Error::LockUnseen,
            "The backups are locked. If no other program is using them, restart the computer",
        ),
        (borg(), "Backup failed"),
    ] {
        let (rig, status) = failing(Op::Prepare, error);
        assert_eq!(rig.said(&status).as_deref(), Some(said));
        assert_eq!(status.last_good, None);
        assert_eq!(rig.fake.count(Op::Create), 0);
    }
}

#[test]
fn a_server_that_is_away_is_tried_after_5_10_20_and_40_minutes_then_hourly() {
    let mut rig = Rig::new();
    rig.fake.down = true;
    let mut tries = Vec::new();
    let mut last = 0;
    let mut said = Vec::new();
    let mut status = rig.tick();
    while rig.computer.now.get() <= march(1, 10, 45) {
        let now = rig.fake.count(Op::Prepare);
        if now > last {
            tries.push((rig.computer.now.get() - march(1, 7, 0)) / MINUTE);
            said.push(rig.said(&status));
            last = now;
        }
        status = rig.later(5 * MINUTE);
    }
    assert_eq!(tries, [0, 5, 15, 35, 75, 135, 195]);
    assert_eq!(said[0], None);
    assert_eq!(said[1], None);
    // Tried at 7:15; the next one is 20 minutes later.
    assert_eq!(said[2].as_deref(), Some("The server does not answer"));
}

#[test]
fn refused_and_a_wrong_passphrase_wait_for_the_next_time() {
    let (mut rig, _) = failing(
        Op::Prepare,
        Error::ServerRefused {
            detail: "no".into(),
        },
    );
    rig.ticks(55 * MINUTE);
    assert_eq!(rig.fake.count(Op::Prepare), 1);
    rig.later(5 * MINUTE);
    assert_eq!(rig.fake.count(Op::Prepare), 2);

    // What is mended on the server by itself is tried again soon.
    let (mut rig, _) = failing(
        Op::Prepare,
        Error::ServerWithoutBorg {
            detail: "no".into(),
        },
    );
    rig.later(5 * MINUTE);
    assert_eq!(rig.fake.count(Op::Create), 1);

    // One odd moment of the keyring or the disk must not end the backups.
    let (mut rig, _) = failing(Op::Prepare, Error::PassphraseWrong);
    rig.ticks(55 * MINUTE);
    assert_eq!(rig.fake.count(Op::Prepare), 1);
    let status = rig.later(5 * MINUTE);
    assert_eq!(rig.said(&status), None);
    assert_eq!(rig.fake.count(Op::Create), 1);

    // The keyring answers without our entry.
    let (mut rig, status) = failing(Op::Prepare, Error::PassphraseNeeded);
    assert_eq!(
        rig.said(&status).unwrap(),
        "Waiting for saved passwords to be unlocked"
    );
    rig.later(5 * MINUTE);
    assert_eq!(rig.fake.count(Op::Create), 1);
}

#[test]
fn a_full_disk_gives_up_its_reserve_and_tries_once_more() {
    let mut rig = Rig::new();
    rig.on_a_disk();
    rig.fake.fail.push_back((Op::Create, Error::Full));
    let status = rig.tick();
    assert_eq!(rig.said(&status), None);
    assert!(status.last_good.is_some());
    let calls: Vec<Op> = rig
        .fake
        .calls
        .iter()
        .copied()
        .filter(|c| matches!(c, Op::Reserve | Op::Create | Op::Compact))
        .collect();
    assert_eq!(
        calls,
        [
            Op::Create,
            Op::Reserve,
            Op::Compact,
            Op::Reserve,
            Op::Create
        ]
    );

    // Still full after that.
    let mut rig = Rig::new();
    rig.on_a_disk();
    for _ in 0..2 {
        rig.fake.fail.push_back((Op::Create, Error::Full));
    }
    let status = rig.tick();
    assert_eq!(rig.said(&status).unwrap(), "The backup disk is full");
    assert_eq!(rig.fake.count(Op::Create), 2);
    assert_eq!(rig.fake.count(Op::Reserve), 2);
}

#[test]
fn a_failed_restore_test_stays_until_one_passes() {
    let mut rig = Rig::new();
    rig.fake.differ = 2;
    let status = rig.tick();
    assert_eq!(
        rig.said(&status).unwrap(),
        "2 of 20 test files came back wrong"
    );
    assert_eq!(rig.computer.notices.borrow().len(), 1);
    let status = rig.at(march(1, 8, 0));
    assert_eq!(
        rig.said(&status).unwrap(),
        "2 of 20 test files came back wrong"
    );
    assert_eq!(rig.fake.count(Op::Test), 1, "once a week");
    assert_eq!(rig.computer.notices.borrow().len(), 1, "one a day");
    rig.fake.differ = 0;
    let status = rig.at(march(8, 7, 0));
    assert_eq!(rig.said(&status), None);
    assert_eq!(status.tested.unwrap().time, Time::from_secs(march(8, 7, 0)));
}

#[test]
fn damage_stops_removing_and_goes_on_backing_up() {
    let mut rig = Rig::new();
    rig.edit(|set| {
        set.keep = Keep {
            hourly: 1,
            daily: 0,
            weekly: 0,
            monthly: 0,
            ..Keep::STANDARD
        };
        set.keep_confirmed = Some(set.keep);
    });
    rig.fake
        .fail
        .push_back((Op::Check, Error::Damaged { detail: "x".into() }));
    let status = rig.tick();
    assert_eq!(rig.said(&status).unwrap(), "These backups are damaged");
    assert_eq!(
        rig.computer.notices.borrow()[0].1,
        "These backups are damaged"
    );
    for hour in 8..=12 {
        rig.at(march(1, hour, 0));
    }
    assert_eq!(rig.fake.count(Op::Create), 6);
    assert_eq!(rig.fake.count(Op::Remove), 0);
    assert_eq!(rig.tick().held, [Held::Damaged]);
    // The round it was found in does not end it. A whole one does, and is made before anything is removed.
    let status = rig.at(march(2, 7, 0));
    assert_eq!(rig.said(&status).unwrap(), "These backups are damaged");
    let status = rig.at(march(3, 7, 0));
    let order: Vec<Op> = rig.fake.calls.iter().rev().take(4).rev().copied().collect();
    assert_eq!(order, [Op::Check, Op::Check, Op::Remove, Op::Compact]);
    assert_eq!((rig.said(&status), status.held), (None, vec![]));
    assert!(status.checked.is_some());
}

#[test]
fn no_good_backup_for_four_hours_awake_is_told_once_a_day() {
    let mut rig = Rig::new();
    rig.tick();
    rig.fake.down = true;
    // Asleep all night: that is no failure.
    rig.at(march(2, 7, 0));
    assert!(rig.computer.notices.borrow().is_empty());
    rig.ticks(3 * HOUR);
    assert!(rig.computer.notices.borrow().is_empty());
    rig.ticks(HOUR);
    let notices = rig.computer.notices.borrow().clone();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].0, "No backup since Mar 1");
    assert!(notices[0].1.starts_with("The server does not answer"));
    rig.ticks(6 * HOUR);
    assert_eq!(rig.computer.notices.borrow().len(), 1);
}

#[test]
fn back_up_now_during_a_run_joins_it() {
    let mut rig = Rig::new();
    let state = rig.folders.state.clone();
    rig.fake.during_create = Some(Box::new(move || ask_now(&state).unwrap()));
    rig.tick();
    rig.fake.during_create = None;
    rig.later(5 * MINUTE);
    assert_eq!(rig.fake.count(Op::Create), 1);
}

/// "Good" is what a fresh list shows, and nothing else follows one that does not.
#[test]
fn a_create_that_leaves_nothing_changes_nothing() {
    let mut rig = Rig::new();
    rig.edit(|set| {
        set.keep = Keep {
            hourly: 1,
            daily: 0,
            weekly: 0,
            monthly: 0,
            ..Keep::STANDARD
        };
        set.keep_confirmed = Some(set.keep);
    });
    for hour in 7..=11 {
        rig.at(march(1, hour, 0));
    }
    let before = rig.tick().last_good;
    let names = rig.fake.names().len();
    rig.fake.loses_archive = true;
    rig.fake.calls.clear();
    // A day later, when a removal would be due.
    let status = rig.at(march(2, 8, 0));
    assert_eq!(status.last_good, before);
    assert_eq!(rig.fake.calls, [Op::Prepare, Op::Create, Op::List]);
    assert_eq!(rig.fake.names().len(), names);
    assert_eq!(rig.said(&status).unwrap(), "Backup failed");
}
