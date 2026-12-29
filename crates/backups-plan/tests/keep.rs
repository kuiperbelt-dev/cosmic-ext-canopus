//! What is kept, compared with what `borg prune --dry-run` says on the same archives.
#![allow(clippy::disallowed_methods)]

mod common;

use std::collections::BTreeSet;
use std::fs;

use backups_core::{ArchiveInfo, Time};
use backups_fixture::Fixture;
use backups_plan::*;
use chrono::Utc;
use chrono_tz::America::New_York;
use common::*;

/// Times with several a day and an hour, across a year's end, a week 53 and a change of summer time.
fn times() -> Vec<String> {
    let mut times = Vec::new();
    for day in [
        "2025-11-02",
        "2025-12-29",
        "2025-12-31",
        "2026-01-01",
        "2026-03-07",
        "2026-03-08",
        "2026-06-30",
        "2026-07-01",
        "2026-10-31",
        "2026-11-01",
        "2026-12-28",
        "2026-12-31",
        "2027-01-01",
        "2027-01-03",
        "2027-01-04",
        "2027-02-27",
        "2027-02-28",
        "2027-03-01",
    ] {
        times.push(format!("{day}T04:30:00"));
    }
    for hour in [
        "00:10", "00:40", "05:00", "05:30", "06:00", "07:00", "12:00", "23:59",
    ] {
        times.push(format!("2027-03-08T{hour}:00"));
        times.push(format!("2027-03-09T{hour}:00"));
    }
    for hour in 0..24 {
        times.push(format!("2027-03-10T{hour:02}:15:00"));
    }
    times
}

struct Repo {
    f: Fixture,
    archives: Vec<ArchiveInfo>,
    _temp: tempfile::TempDir,
}

fn repo() -> Repo {
    let temp = tempfile::tempdir().unwrap();
    let f = Fixture {
        dir: temp.path().to_path_buf(),
    };
    fs::create_dir_all(f.live().join("home/ada")).unwrap();
    fs::create_dir_all(f.dir.join("home")).unwrap();
    f.run(&["init", "--encryption", "none", f.repo().to_str().unwrap()]);
    let archives = times()
        .iter()
        .enumerate()
        .map(|(n, time)| {
            let name = format!("a{n}");
            f.backup(&name, time);
            archive(n as u8, &name, "laptop", at(&format!("{time}Z")))
        })
        .collect();
    Repo {
        f,
        archives,
        _temp: temp,
    }
}

impl Repo {
    /// The names borg would remove.
    fn prune(&self, zone: &str, args: &[String]) -> BTreeSet<String> {
        let out = self
            .f
            .command("borg")
            .env("TZ", zone)
            .args(["prune", "--dry-run", "--list"])
            .args(args)
            .arg(self.f.repo())
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "{}",
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8(out.stderr)
            .unwrap()
            .lines()
            .filter(|l| l.starts_with("Would prune:"))
            .map(|l| l.split_whitespace().nth(2).unwrap().to_string())
            .collect()
    }

    fn removed(&self, plan: &KeepPlan) -> BTreeSet<String> {
        self.archives
            .iter()
            .filter(|a| plan.remove.contains(&a.id))
            .map(|a| a.name.clone())
            .collect()
    }
}

fn keep(hourly: u32, daily: u32, weekly: u32, monthly: u32, yearly: u32) -> Keep {
    Keep {
        everything: false,
        hourly,
        daily,
        weekly,
        monthly,
        yearly,
    }
}

#[test]
fn the_plan_equals_borgs_prune() {
    let repo = repo();
    let rules = [
        Keep::STANDARD,
        Keep::LESS,
        keep(5, 0, 0, 0, 0),
        keep(3, 4, 3, 0, 0),
        keep(0, 0, 9, 4, 2),
        keep(4, 100, 0, ALL, 1),
    ];
    let tz_names = ["UTC", "America/New_York"];
    for rule in rules {
        let mut args = Vec::new();
        for (name, n) in [
            ("hourly", rule.hourly),
            ("daily", rule.daily),
            ("weekly", rule.weekly),
            ("monthly", rule.monthly),
            ("yearly", rule.yearly),
        ] {
            let n = if n == ALL { -1 } else { i64::from(n) };
            if n != 0 {
                args.push(format!("--keep-{name}={n}"));
            }
        }
        for zone in tz_names {
            let plan = match zone {
                "UTC" => plan(&rule, &repo.archives, &[], &Utc),
                _ => plan(&rule, &repo.archives, &[], &New_York),
            };
            let mut theirs = repo.prune(zone, &args);
            // The newest three stay whatever the rule says.
            for a in &repo.archives[repo.archives.len() - 3..] {
                theirs.remove(&a.name);
            }
            assert_eq!(repo.removed(&plan), theirs, "{rule:?} {zone}");
            assert_eq!(plan.keep.len() + plan.remove.len(), repo.archives.len());
        }
    }
}

fn hourly_backups(n: u8, newest: Time) -> Vec<ArchiveInfo> {
    (0..n)
        .map(|i| {
            let time = plus(newest, -i64::from(i) * HOUR);
            archive(i, &format!("a{i}"), "laptop", time)
        })
        .collect()
}

#[test]
fn keeping_everything_removes_nothing_and_no_rule_removes_all() {
    let ours = hourly_backups(10, at("2027-03-10T14:00:00Z"));
    assert!(plan(&Keep::EVERYTHING, &ours, &[], &Utc).remove.is_empty());
    let none = plan(&keep(0, 0, 0, 0, 0), &ours, &[], &Utc);
    assert_eq!(none.keep.len(), 3);
    assert!(none.keep.iter().all(|(_, why)| *why == Reason::Newest));
}

fn set_with(rule: Keep, confirmed: bool) -> Set {
    let mut set = set();
    set.keep = rule;
    set.keep_confirmed = confirmed.then_some(rule);
    set
}

#[test]
fn a_clock_ten_years_ahead_removes_nothing() {
    let ours = hourly_backups(10, at("2027-03-10T14:00:00Z"));
    let set = set_with(Keep::STANDARD, false);
    // Counts, never ages: ten years later the same backups are kept.
    let now = at("2037-03-10T14:00:00Z");
    assert_eq!(removal(&set, &ours, now, None, &[], &Utc), Ok(vec![]));
    // Backups dated in the future: a clock is wrong, and nothing goes.
    let set = set_with(keep(1, 0, 0, 0, 0), true);
    let now = at("2027-03-09T13:59:00Z");
    assert_eq!(
        removal(&set, &ours, now, None, &[], &Utc),
        Err(vec![Held::Clock(at("2027-03-10T14:00:00Z"))])
    );
    // Left out of the count as the user chose, it holds nothing up.
    let mut without = set.clone();
    without.not_counted = vec![ours[0].id];
    let counted = counting(&without, ours.clone());
    assert_eq!(counted, ours[1..]);
    assert!(removal(&without, &counted, now, None, &[], &Utc).is_ok());
    let now = at("2027-03-09T14:00:00Z");
    assert!(removal(&set, &ours, now, None, &[], &Utc).is_ok());
}

#[test]
fn a_changed_rule_waits_for_its_preview() {
    let ours = hourly_backups(10, at("2027-03-10T14:00:00Z"));
    let now = at("2027-03-10T15:00:00Z");
    // Seven of ten would go.
    let mut set = set_with(keep(1, 0, 0, 0, 0), false);
    set.keep_changed = Some(plus(now, -DAY));
    assert_eq!(
        removal(&set, &ours, now, None, &[], &Utc),
        Err(vec![Held::Unconfirmed(7)])
    );
    set.keep_confirmed = Some(keep(2, 0, 0, 0, 0));
    assert_eq!(
        removal(&set, &ours, now, None, &[], &Utc),
        Err(vec![Held::Unconfirmed(7)])
    );
    set.keep_confirmed = Some(set.keep);
    assert_eq!(removal(&set, &ours, now, None, &[], &Utc).unwrap().len(), 7);
    // Just changed: not before an hour has passed.
    set.keep_changed = Some(plus(now, -HOUR + 1));
    assert_eq!(
        removal(&set, &ours, now, None, &[], &Utc),
        Err(vec![Held::Changed])
    );
    set.keep_changed = Some(plus(now, -HOUR));
    assert!(removal(&set, &ours, now, None, &[], &Utc).is_ok());
    // Half or less needs no yes.
    let set = set_with(keep(5, 0, 0, 0, 0), false);
    let gone = removal(&set, &ours, now, None, &[], &Utc).unwrap();
    assert_eq!(gone.len(), 5, "half may go without a yes");
}

#[test]
fn many_go_without_a_yes_when_the_rule_is_the_one_before() {
    let ours = hourly_backups(10, at("2027-03-10T14:00:00Z"));
    let now = at("2027-03-10T15:00:00Z");
    let set = set_with(keep(1, 0, 0, 0, 0), false);
    let gone = |applied| removal(&set, &ours, now, applied, &[], &Utc).map(|gone| gone.len());
    assert_eq!(gone(None), Ok(7), "a rule that was never changed");
    assert_eq!(gone(Some(set.keep)), Ok(7));
    assert_eq!(
        gone(Some(keep(2, 0, 0, 0, 0))),
        Err(vec![Held::Unconfirmed(7)])
    );
}

#[test]
fn the_last_backups_with_files_stay_as_if_no_newer_one_were_made() {
    // Two a day for ten days; from the sixth on they lack a folder.
    let first = at("2027-03-01T08:00:00Z");
    let ours: Vec<ArchiveInfo> = (0..20)
        .map(|i| archive(i, "a", "laptop", plus(first, i64::from(i) * 12 * HOUR)))
        .collect();
    let rule = keep(0, 3, 0, 0, 0);
    let kept = |last: &[Time]| {
        let mut kept: Vec<u8> = plan(&rule, &ours, last, &Utc)
            .keep
            .iter()
            .map(|(id, _)| ours.iter().position(|a| a.id == *id).unwrap() as u8)
            .collect();
        kept.sort_unstable();
        kept
    };
    // The last of each of three days, and the newest three.
    assert_eq!(kept(&[]), [15, 17, 18, 19]);
    assert_eq!(kept(&[ours[9].time]), [5, 7, 8, 9, 15, 17, 18, 19]);
    assert_eq!(kept(&[ours[9].time, ours[1].time])[..2], [0, 1]);
}
