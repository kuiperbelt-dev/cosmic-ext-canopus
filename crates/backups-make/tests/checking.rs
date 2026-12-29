//! What the restore test and the check of the repository say, and for how long it holds.

mod common;

use backups_core::{Error, Time};
use backups_make::Op;
use backups_plan::*;
use common::*;

/// Keeps one backup, and is confirmed.
fn keeps_one(rig: &mut Rig) {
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
}

#[test]
fn damage_stays_until_a_round_is_whole_from_start_to_end() {
    let mut rig = Rig::new();
    keeps_one(&mut rig);
    let damage = || Error::Damaged { detail: "x".into() };
    rig.fake.parts = 1;
    rig.tick();
    // The second part of the first round is damaged. Borg goes on behind it.
    rig.fake.fail.push_back((Op::Check, damage()));
    rig.at(march(2, 8, 0));
    rig.fake.parts = 1;
    for day in 3..=4 {
        let status = rig.at(march(day, 8, 0));
        assert_eq!(rig.said(&status).unwrap(), "These backups are damaged");
        assert_eq!(status.checked, None, "{day}");
    }
    assert_eq!(rig.fake.count(Op::Remove), 0);
    // The next round starts at once, a part a day, and is whole.
    rig.fake.parts = 1;
    let status = rig.at(march(5, 8, 0));
    assert_eq!(rig.said(&status).unwrap(), "These backups are damaged");
    let status = rig.at(march(6, 8, 0));
    assert_eq!((rig.said(&status), status.held), (None, vec![]));
    assert_eq!(status.checked, Some(Time::from_secs(march(6, 8, 0))));
    assert_eq!(rig.fake.count(Op::Remove), 1);
}

#[test]
fn backups_that_were_never_checked_are_told() {
    let mut rig = Rig::new();
    rig.edit(|set| set.schedule = Schedule::Daily { hour: 7, minute: 0 });
    for day in 0..=31 {
        rig.fake.fail.clear();
        rig.fake.fail.push_back((Op::Check, Error::Busy));
        let status = rig.at(march(1, 7, 0) + day * DAY);
        let said =
            (day >= 30).then_some("The backups have not been checked since Mar 1".to_string());
        assert_eq!(rig.said(&status), said, "{day}");
    }
    assert_eq!(rig.computer.notices.borrow().len(), 1);
    // So late, it is not put off on battery either.
    rig.fake.fail.clear();
    rig.computer.battery.set(Some(90));
    let status = rig.later(DAY);
    assert_eq!(rig.said(&status), None);
}

#[test]
fn a_full_disk_frees_nothing_on_damaged_backups() {
    let damaged = |rig: &mut Rig| {
        let damage = Error::Damaged { detail: "x".into() };
        rig.fake.fail.push_back((Op::Check, damage));
    };
    let differs = |rig: &mut Rig| rig.fake.differ = 1;
    let unreadable = |rig: &mut Rig| {
        let damage = Error::Damaged { detail: "x".into() };
        rig.fake.fail.push_back((Op::Test, damage));
    };
    for harm in [damaged as fn(&mut Rig), differs, unreadable] {
        let mut rig = Rig::new();
        keeps_one(&mut rig);
        harm(&mut rig);
        rig.tick();
        rig.fake.calls.clear();
        rig.fake.fail.push_back((Op::Create, Error::Full));
        let status = rig.at(march(1, 8, 0));
        assert!(
            rig.all_said(&status)
                .contains(&"The backup disk is full".to_string())
        );
        assert_eq!(status.held, [Held::Damaged]);
        let made = [Op::Create, Op::Reserve, Op::Remove, Op::Compact].map(|op| rig.fake.count(op));
        assert_eq!(made, [1, 0, 0, 0]);
    }
}
