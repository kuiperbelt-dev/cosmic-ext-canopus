mod common;

use backups_core::Time;
use backups_plan::*;
use chrono::{DateTime, TimeZone, Utc, Weekday};
use chrono_tz::America::New_York;
use common::*;

fn utc(t: Time) -> DateTime<Utc> {
    Utc.timestamp_opt(t.secs(), 0).unwrap()
}

fn after(good: &str) -> History {
    History {
        good: Some(at(good)),
        tried: Some(at(good)),
        ..History::default()
    }
}

fn check(schedule: Schedule, history: &History, now: &str, c: &Conditions) -> Due {
    due(&schedule, history, utc(at(now)), c)
}

fn mains() -> Conditions {
    Conditions::default()
}

#[test]
fn hourly_is_an_hour_after_the_last_good_start() {
    let h = after("2027-03-10T14:00:00Z");
    let due = |now| check(Schedule::Hourly, &h, now, &mains());
    assert_eq!(
        due("2027-03-10T14:59:59Z"),
        Due::At(at("2027-03-10T15:00:00Z"))
    );
    assert_eq!(due("2027-03-10T15:00:00Z"), Due::Now);
    // A night asleep: once, now.
    assert_eq!(due("2027-03-11T07:00:00Z"), Due::Now);
    assert_eq!(
        check(
            Schedule::Hourly,
            &History::default(),
            "2027-03-10T14:00:00Z",
            &mains()
        ),
        Due::Now
    );
}

#[test]
fn a_clock_put_back_makes_it_due() {
    let h = after("2027-03-10T14:00:00Z");
    assert_eq!(
        check(Schedule::Hourly, &h, "2027-03-10T13:00:00Z", &mains()),
        Due::Now
    );
    let daily = Schedule::Daily {
        hour: 12,
        minute: 0,
    };
    assert_eq!(check(daily, &h, "2026-03-10T13:00:00Z", &mains()), Due::Now);
}

#[test]
fn daily_and_weekly_come_at_their_time_or_the_first_tick_after() {
    let daily = Schedule::Daily {
        hour: 12,
        minute: 0,
    };
    let h = after("2027-03-10T12:00:30Z");
    assert_eq!(
        check(daily, &h, "2027-03-11T11:59:00Z", &mains()),
        Due::At(at("2027-03-11T12:00:00Z"))
    );
    assert_eq!(check(daily, &h, "2027-03-11T12:03:00Z", &mains()), Due::Now);
    assert_eq!(check(daily, &h, "2027-03-20T03:00:00Z", &mains()), Due::Now);
    // A backup by hand before noon: today's still comes.
    let h = after("2027-03-11T09:00:00Z");
    assert_eq!(
        check(daily, &h, "2027-03-11T10:00:00Z", &mains()),
        Due::At(at("2027-03-11T12:00:00Z"))
    );
    // March 10, 2027 is a Wednesday.
    let weekly = Schedule::weekly(Weekday::Mon, 9, 0);
    let h = after("2027-03-10T12:00:00Z");
    assert_eq!(
        check(weekly, &h, "2027-03-11T12:00:00Z", &mains()),
        Due::At(at("2027-03-15T09:00:00Z"))
    );
}

#[test]
fn summer_time_neither_loses_nor_doubles_a_day() {
    let daily = Schedule::Daily {
        hour: 2,
        minute: 30,
    };
    let ny = |t: &str| utc(at(t)).with_timezone(&New_York);
    let ask = |good: &str, now: &str| due(&daily, &after(good), ny(now), &mains());
    // March 14, 2027: 2:00 to 3:00 does not exist. 3:30 EDT stands for 2:30.
    assert_eq!(
        ask("2027-03-13T07:30:00Z", "2027-03-14T05:00:00Z"),
        Due::At(at("2027-03-14T07:30:00Z"))
    );
    // November 7, 2027: 1:00 to 2:00 comes twice.
    let daily = Schedule::Daily {
        hour: 1,
        minute: 30,
    };
    let ask = |good: &str, now: &str| due(&daily, &after(good), ny(now), &mains());
    assert_eq!(
        ask("2027-11-06T05:30:00Z", "2027-11-07T05:30:00Z"),
        Due::Now
    );
    // Made at the first 1:30: the second one is not due again.
    assert_eq!(
        ask("2027-11-07T05:30:00Z", "2027-11-07T06:30:00Z"),
        Due::At(at("2027-11-08T06:30:00Z"))
    );
}

#[test]
fn after_a_failure_it_tries_again() {
    let mut h = after("2027-03-10T14:00:00Z");
    h.tried = Some(at("2027-03-10T15:00:00Z"));
    for (failures, minutes) in [(1, 5), (2, 10), (3, 20), (4, 40), (5, 60), (40, 60)] {
        h.failures = failures;
        let next = plus(at("2027-03-10T15:00:00Z"), minutes * 60);
        let now = utc(plus(next, -1));
        assert_eq!(
            due(&Schedule::Hourly, &h, now, &mains()),
            Due::At(next),
            "{failures}"
        );
        assert_eq!(due(&Schedule::Hourly, &h, utc(next), &mains()), Due::Now);
    }
    h.failures = 1;
    h.retry = Retry::NextDue;
    assert_eq!(
        check(Schedule::Hourly, &h, "2027-03-10T15:30:00Z", &mains()),
        Due::At(at("2027-03-10T16:00:00Z"))
    );
    let daily = Schedule::Daily {
        hour: 12,
        minute: 0,
    };
    assert_eq!(
        check(daily, &h, "2027-03-10T15:30:00Z", &mains()),
        Due::At(at("2027-03-11T12:00:00Z"))
    );
    // A first backup that failed waits too.
    let first = History {
        tried: Some(at("2027-03-10T15:00:00Z")),
        failures: 1,
        ..History::default()
    };
    assert_eq!(
        check(Schedule::Hourly, &first, "2027-03-10T15:01:00Z", &mains()),
        Due::At(at("2027-03-10T15:05:00Z"))
    );
}

#[test]
fn battery_network_and_disk() {
    let h = after("2027-03-10T14:00:00Z");
    let due = |now: &str, c: Conditions| check(Schedule::Hourly, &h, now, &c);
    let battery = |charge| Conditions {
        battery: Some(charge),
        ..Conditions::default()
    };
    let later = "2027-03-10T16:00:00Z";
    assert_eq!(due(later, battery(90)), Due::Waiting(Why::Power));
    let day_old = "2027-03-11T14:00:00Z";
    assert_eq!(due(day_old, battery(31)), Due::Now);
    assert_eq!(due(day_old, battery(30)), Due::Waiting(Why::Power));
    assert_eq!(
        due("2027-03-11T13:59:00Z", battery(90)),
        Due::Waiting(Why::Power)
    );
    let metered = |remote, metered_allowed| Conditions {
        remote,
        metered: true,
        metered_allowed,
        ..Conditions::default()
    };
    assert_eq!(due(later, metered(true, false)), Due::Waiting(Why::Network));
    assert_eq!(due(later, metered(true, true)), Due::Now);
    assert_eq!(due(later, metered(false, false)), Due::Now);
    let away = Conditions {
        disk_away: Some("Field Disk".into()),
        ..Conditions::default()
    };
    assert_eq!(
        due(later, away.clone()),
        Due::Waiting(Why::Disk("Field Disk".into()))
    );
    // Not due yet: nothing is waited for.
    assert_eq!(
        due("2027-03-10T14:10:00Z", away),
        Due::At(at("2027-03-10T15:00:00Z"))
    );
}

#[test]
fn back_up_now_runs_whatever_the_schedule() {
    let h = after("2027-03-10T14:00:00Z");
    let c = Conditions {
        asked: true,
        battery: Some(5),
        remote: true,
        metered: true,
        ..Conditions::default()
    };
    assert_eq!(
        check(Schedule::Manual, &h, "2027-03-10T14:01:00Z", &c),
        Due::Now
    );
    let away = Conditions {
        disk_away: Some("Field Disk".into()),
        ..c
    };
    assert_eq!(
        check(Schedule::Manual, &h, "2027-03-10T14:01:00Z", &away),
        Due::Waiting(Why::Disk("Field Disk".into()))
    );
    assert_eq!(
        check(Schedule::Manual, &h, "2027-03-20T14:01:00Z", &mains()),
        Due::ByHand
    );
}
