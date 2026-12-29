//! What is removed over months in which much goes wrong, and what is said when nothing is removed.

mod common;

use std::collections::BTreeSet;

use backups_core::{Error, Time};
use backups_make::Op;
use backups_plan::*;
use chrono::{DateTime, Datelike, Local};
use common::*;

/// The rule that is easiest to see at work.
fn hourly(count: u32) -> Keep {
    Keep {
        hourly: count,
        daily: 0,
        weekly: 0,
        monthly: 0,
        ..Keep::STANDARD
    }
}

fn killed() -> Error {
    Error::Borg {
        code: None,
        message: "made up".into(),
    }
}

#[test]
fn a_removal_that_was_cut_short_is_made_up_for() {
    let mut rig = Rig::new();
    // Three days of the standard rule, whose removals are all interrupted.
    for day in 1..=3 {
        for hour in 0..24 {
            for error in [Error::Canceled, killed()] {
                rig.fake.fail.push_back((Op::Remove, error));
            }
            rig.at(march(day, hour, 0));
        }
    }
    assert_eq!(rig.ours().len(), 72);
    let status = read_status(&rig.folders.state);
    assert_eq!(
        rig.said(&status).unwrap(),
        "Old backups could not be removed"
    );
    // More than half of them are due by now.
    rig.fake.fail.clear();
    let status = rig.at(march(4, 0, 0));
    assert_eq!((rig.said(&status), status.held), (None, vec![]));
    // 24 hours, the last of the two days before those, and the oldest.
    assert_eq!(rig.ours().len(), 27);
}

#[test]
fn a_changed_rule_that_takes_many_waits_for_a_yes_and_says_so() {
    let mut rig = Rig::new();
    for hour in 0..=23 {
        rig.at(march(1, hour, 0));
    }
    let changed = Some(Time::from_secs(march(1, 23, 0)));
    rig.edit(|set| (set.keep, set.keep_changed) = (hourly(4), changed));
    let status = rig.at(march(2, 0, 0));
    assert_eq!(
        rig.said(&status).unwrap(),
        "21 old backups wait to be removed"
    );
    assert_eq!(rig.ours().len(), 25);
    rig.edit(|set| set.keep_confirmed = Some(set.keep));
    let status = rig.at(march(2, 1, 0));
    assert_eq!((rig.said(&status), status.held), (None, vec![]));
    assert_eq!(rig.ours().len(), 4);
}

#[test]
fn a_backup_from_the_future_stops_removing_and_is_told_of() {
    let mut rig = Rig::new();
    rig.edit(|set| set.keep = hourly(1));
    for hour in 7..=12 {
        rig.at(march(1, hour, 0));
    }
    let ahead = Local::now().timezone();
    let ahead = chrono::TimeZone::with_ymd_and_hms(&ahead, 2036, 3, 10, 12, 0, 0).unwrap();
    rig.at(ahead.timestamp());
    let before = rig.ours().len();
    for day in 2..=9 {
        let status = rig.at(march(day, 12, 0));
        assert_eq!(
            rig.said(&status).unwrap(),
            "Old backups are kept: one is dated Mar 10, 2036"
        );
    }
    assert_eq!(rig.ours().len(), before + 8);
}

/// The names that have to be there whatever happened, of all backups ever made: the newest three, the last of each of
/// the newest 30 days with a backup, of each of the newest 52 weeks, and of every month.
fn needed(rig: &Rig, made: &BTreeSet<i64>) -> BTreeSet<String> {
    let local = |time: i64| {
        DateTime::from_timestamp(time, 0)
            .unwrap()
            .with_timezone(&Local)
    };
    let mut needed: BTreeSet<i64> = made.iter().rev().take(3).copied().collect();
    let mut last_of = |count: usize, period: &dyn Fn(DateTime<Local>) -> (i32, u32)| {
        let mut seen = Vec::new();
        for time in made.iter().rev() {
            let this = period(local(*time));
            if !seen.contains(&this) && seen.len() < count {
                seen.push(this);
                needed.insert(*time);
            }
        }
    };
    last_of(30, &|t| (t.year(), t.ordinal()));
    last_of(52, &|t| (t.iso_week().year(), t.iso_week().week()));
    last_of(usize::MAX, &|t| (t.year(), t.month()));
    needed.into_iter().map(|t| rig.name(t)).collect()
}

/// Four months, a backup every three hours of the day, and each day one of the things that go wrong.
#[test]
fn months_of_trouble_never_take_a_backup_that_the_rule_keeps() {
    std::thread::scope(|threads| {
        for seed in 1..=6 {
            threads.spawn(move || months_of_trouble(seed));
        }
    });
}

fn months_of_trouble(seed: u64) {
    let mut random = seed;
    let mut draw = |of: u64| {
        random = random
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (random >> 33) % of
    };
    let mut rig = Rig::new();
    rig.on_a_disk();
    let folder = rig.folders.homes.home.join("Pictures");
    std::fs::create_dir(&folder).unwrap();
    std::fs::write(folder.join("file"), "x").unwrap();
    rig.edit(|set| set.roots = vec![set.roots[0].join("letter"), folder.clone()]);
    let mut made = BTreeSet::new();
    let mut names = BTreeSet::new();
    // The last backup with files of the folder, while it is empty.
    let mut last_with = None;
    for day in 0..120 {
        rig.fake.fail.clear();
        rig.fake.files = 1000;
        let trouble = draw(10);
        match trouble {
            0 => (0..20).for_each(|_| rig.fake.fail.push_back((Op::Remove, Error::Canceled))),
            1 => (0..20).for_each(|_| rig.fake.fail.push_back((Op::Remove, killed()))),
            2 => (0..20).for_each(|_| rig.fake.fail.push_back((Op::Create, Error::Full))),
            3 => rig.fake.files = 100,
            4 => drop(std::fs::remove_file(
                rig.folders.app.data.join("state.json"),
            )),
            5 => std::fs::write(folder.join("file"), "x").unwrap(),
            6 => {
                let _ = std::fs::remove_file(folder.join("file"));
            }
            7 => rig.fake.differ = 1,
            8 => rig.fake.differ = 0,
            _ => {}
        }
        for hour in (7..=22).step_by(3) {
            let by_hand = trouble == 9 && hour > 18;
            for extra in 0..if by_hand { 20 } else { 1 } {
                let time = march(1, hour, 0) + day * DAY + extra * MINUTE;
                rig.computer.now.set(time);
                let status = if by_hand { rig.now() } else { rig.tick() };
                if status.last_good.as_ref().map(|g| g.time.secs()) == Some(time) {
                    made.insert(time);
                    names.insert(rig.name(time));
                    if folder.join("file").exists() {
                        last_with = Some(time);
                    }
                }
                if let Some(Trouble {
                    what: Problem::FarFewer(id),
                    ..
                }) = status.trouble
                    && draw(4) == 0
                {
                    rig.edit(|set| set.fewer_ok = Some(id));
                }
            }
        }
        let ours: BTreeSet<String> = rig.ours().into_iter().collect();
        let lost: Vec<_> = needed(&rig, &made).difference(&ours).cloned().collect();
        assert!(
            lost.is_empty(),
            "seed {seed}, day {day}, {trouble}: {lost:?}"
        );
        if let Some(last) = last_with {
            let last = rig.name(last);
            assert!(ours.contains(&last), "seed {seed}, day {day}: {last}");
        }
        let strange: Vec<_> = ours.difference(&names).collect();
        assert!(strange.is_empty(), "{strange:?}");
    }
    // And it did remove: far fewer are left than were made.
    assert!(rig.fake.count(Op::Remove) > 20);
    assert!(
        rig.ours().len() * 4 < made.len(),
        "{} of {}",
        rig.ours().len(),
        made.len()
    );
}

#[test]
fn the_last_good_backup_stays_when_the_clock_was_ahead_before() {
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
    rig.tick();
    for hour in 13..=15 {
        rig.at(march(2, hour, 0));
    }
    // The clock is right again.
    rig.computer.now.set(march(2, 9, 0));
    let status = rig.now();
    let good = status.last_good.unwrap();
    assert_eq!(good.time, Time::from_secs(march(2, 9, 0)));
    assert!(rig.fake.archives.iter().any(|a| a.id == good.archive));
}
