//! How the backups are doing, from `status.json` alone: what the Overview and the applet both say.

use backups_core::Time;
use backups_plan::{
    Button, By, Line, Problem, Schedule, Standing, State, Status, Step, Trouble, Why, name,
    standing,
};

use crate::fl;
use crate::words::{self, clock_time, moment};

/// The four states of the applet's icon.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Mood {
    Fine,
    Running,
    NeedsYou,
    /// Waiting for something, or held up by another program.
    Paused,
}

pub fn mood(status: &Status, by: By, now: Time) -> Mood {
    match standing(status, by, now) {
        Standing::Running(_) => Mood::Running,
        Standing::Paused => Mood::Paused,
        s if s.warns() => Mood::NeedsYou,
        _ if matches!(status.state, State::Waiting(_)) => Mood::Paused,
        _ => Mood::Fine,
    }
}

/// The trouble that the large line names, if it names one.
pub fn cause(standing: &Standing) -> Option<&Problem> {
    match standing {
        Standing::Damaged(problem) | Standing::Failed(problem) => Some(problem),
        Standing::DiskFull => Some(&Problem::DiskFull),
        _ => None,
    }
}

/// One trouble in words.
fn said(status: &Status, problem: &Problem, now: Time) -> String {
    let trouble = status.troubles().find(|t| t.what == *problem).cloned();
    let only = Status {
        trouble: Some(trouble.unwrap_or(Trouble {
            what: problem.clone(),
            since: now,
        })),
        ..Status::default()
    };
    backups_plan::line(&only, words::local(now)).map_or_else(String::new, |l| l.text)
}

/// The large line.
pub fn headline(status: &Status, by: By, now: Time) -> String {
    let standing = standing(status, by, now);
    if let Some(problem) = cause(&standing) {
        return said(status, problem, now);
    }
    match standing {
        Standing::Running(step) => running_words(status, step),
        Standing::NotRunning => fl!("not-running"),
        Standing::Paused => fl!("paused"),
        Standing::Theirs => fl!("made-by-vorta"),
        Standing::Unprotected => fl!("none-made-here"),
        Standing::Never(_) => fl!("none-yet"),
        Standing::Old(last) if by == By::Us(Schedule::Manual) => {
            let days = words::days_ago(last, now);
            fl!("last-backup-days", days = days)
        }
        Standing::Old(last) => fl!("no-backup-since", day = words::day(last, now)),
        Standing::Except(folders) => match folders.as_slice() {
            [one] => fl!("except-one", name = name(one)),
            [one, two] => fl!("except-two", one = name(one), two = name(two)),
            more => fl!("except-more", count = more.len()),
        },
        Standing::Damaged(_) | Standing::Failed(_) | Standing::DiskFull => unreachable!(),
        Standing::BackedUp => fl!("backed-up"),
    }
}

/// The large line of a run: what it does, as far as its numbers tell.
fn running_words(status: &Status, step: Step) -> String {
    let State::Running {
        files, new_bytes, ..
    } = status.state
    else {
        return step_words(step);
    };
    match step {
        Step::BackingUp if files == 0 => starting(status),
        Step::Preparing => starting(status),
        Step::BackingUp if new_bytes == 0 => fl!("looking-for-changes"),
        _ => step_words(step),
    }
}

/// What a backup that is under way but has no number yet says.
pub fn starting(status: &Status) -> String {
    match status.last_good {
        Some(_) => fl!("starting-backup"),
        None => fl!("starting-first"),
    }
}

/// Whether "Back up now" starts a run that does something.
pub fn can_run(status: &Status, by: By) -> bool {
    matches!(by, By::Us(_))
        && matches!(
            status.state,
            State::Idle | State::Waiting(Why::Power | Why::Network)
        )
}

/// Whether nothing but an action of the user's lets the next run succeed.
fn needs_person(problem: &Problem) -> bool {
    matches!(
        problem,
        Problem::ServerRefused
            | Problem::ServerUnknown(_)
            | Problem::ServerFolder(_)
            | Problem::ServerWithoutBorg
            | Problem::ServerBorgTooOld
            | Problem::NoPermission
            | Problem::WrongPassphrase
            | Problem::NotYours
            | Problem::NeedsBorg
            | Problem::Settings
            | Problem::NoFiles
            | Problem::DiskFull
            | Problem::ComputerFull
    )
}

pub fn step_words(step: Step) -> String {
    match step {
        Step::Preparing => fl!("step-preparing"),
        Step::BackingUp => fl!("step-backing-up"),
        Step::Removing => fl!("step-removing"),
        Step::Freeing => fl!("step-freeing"),
        Step::Checking => fl!("step-checking"),
        Step::Testing => fl!("step-testing"),
    }
}

/// What a run has done so far, such as `1,204 files · 1.4 GB new`. The time left is in [`line`].
pub fn progress(state: &State) -> Option<String> {
    let State::Running {
        files, new_bytes, ..
    } = state
    else {
        return None;
    };
    let mut parts = Vec::new();
    if *files > 0 {
        let count: u64 = *files;
        parts.push(fl!(
            "file-count",
            count = count,
            number = words::count(count)
        ));
    }
    if *new_bytes > 0 {
        parts.push(fl!("new-bytes", size = words::size(*new_bytes)));
    }
    (!parts.is_empty()).then(|| parts.join(" · "))
}

/// The progress bar of a run and the line under it.
#[derive(Clone, Debug, PartialEq)]
pub struct Bar {
    /// How much of it is read, from 0 to 1. `None` where that cannot be told.
    pub part: Option<f32>,
    /// `120 of 372 GB · about 25 minutes left`, what has been counted, or what [`progress`] says without a total.
    pub line: Option<String>,
    /// Whether `line` says the time left.
    pub timed: bool,
}

/// A run is not at its end while it is under way, even when it has read all that was expected.
const MOST: f32 = 0.99;

/// `None` when nothing runs.
pub fn bar(state: &State) -> Option<Bar> {
    let State::Running {
        step,
        left,
        read,
        total,
        ..
    } = state
    else {
        return None;
    };
    let (read, total) = (*read, *total);
    if *step == Step::Preparing {
        let line = (total > 0).then(|| fl!("counting-so-far", size = words::size(total)));
        return Some(Bar {
            part: None,
            line,
            timed: false,
        });
    }
    if *step != Step::BackingUp || read == 0 || total == 0 {
        return Some(Bar {
            part: None,
            line: progress(state),
            timed: false,
        });
    }
    let mut line = words::amount(read, total);
    if let Some(left) = left {
        let left = backups_plan::time_left(*left);
        let mut letters = left.chars();
        let first = letters.next().into_iter().flat_map(char::to_lowercase);
        line = format!("{line} · {}{}", first.collect::<String>(), letters.as_str());
    } else if read < total {
        line = format!("{line} · {}", fl!("working-out-time"));
    }
    Some(Bar {
        part: Some((read as f64 / total as f64).min(f64::from(MOST)) as f32),
        line: Some(line),
        timed: left.is_some(),
    })
}

/// When the last backup was made and how long it took. `None` when the large line says how old it is.
pub fn last_good(status: &Status, by: By, now: Time) -> Option<String> {
    let good = status.last_good.as_ref()?;
    if matches!(standing(status, by, now), Standing::Old(_)) {
        return None;
    }
    let line = fl!("last-backup", when = age(good.time, now));
    Some(match good.took {
        Some(took) => format!("{line} · {}", words::took(took)),
        None => line,
    })
}

/// `264 MB new · 1.2 TB in all`, of the last backup.
pub fn last_size(status: &Status) -> Option<String> {
    let (all, new) = status.last_good.as_ref()?.size?;
    Some(fl!(
        "last-size",
        new = words::size(new),
        all = words::size(all)
    ))
}

/// `Today, 5:44 AM`, and past yesterday `Dec 10 (17 days ago)`.
pub fn age(time: Time, now: Time) -> String {
    let days = words::days_ago(time, now);
    if days < 2 {
        return moment(time, now);
    }
    fl!("day-ago", day = words::day(time, now), days = days)
}

/// When a backup is made next, or that none is by itself.
pub fn next(status: &Status, by: By, now: Time) -> Option<String> {
    let By::Us(schedule) = by else {
        return None;
    };
    let standing = standing(status, by, now);
    if matches!(
        standing,
        Standing::Running(_) | Standing::NotRunning | Standing::Paused
    ) || matches!(
        status.state,
        State::Held(_) | State::Waiting(Why::Disk(_) | Why::Keyring)
    ) {
        return None;
    }
    let when = status.next.map(|next| {
        if words::days_ago(next, now) == 0 {
            clock_time(next)
        } else {
            moment(next, now)
        }
    });
    if status.troubles().any(|t| t.what == Problem::Stopped) {
        return Some(match when {
            Some(when) => fl!("stopped-next", when = when),
            None => fl!("stopped"),
        });
    }
    if schedule == Schedule::Manual {
        return Some(fl!("automatic-off"));
    }
    if status.troubles().any(|t| needs_person(&t.what)) {
        return None;
    }
    Some(fl!("next", when = when?))
}

/// The most urgent line that says something besides the large one.
pub fn line(status: &Status, by: By, now: Time) -> Option<Line> {
    lines(status, by, now)
        .into_iter()
        .find(|l| !l.text.is_empty())
}

/// The lines that say what is wrong, waited for or to be answered, with their buttons. What the large line says
/// already is only there for a field or the report, without words; a simple button of it goes beside the large line.
pub fn lines(status: &Status, by: By, now: Time) -> Vec<Line> {
    if !matches!(by, By::Us(_)) {
        return Vec::new();
    }
    let standing = standing(status, by, now);
    let cause = cause(&standing);
    let mut listed = status.clone();
    // The next try is what [`next`] says, as is that the user stopped the last one.
    listed.next = None;
    let kept: Vec<Trouble> = listed
        .troubles()
        .filter(|t| t.what != Problem::Stopped)
        .cloned()
        .collect();
    listed.set_troubles(kept);
    let shown = backups_plan::lines(&listed, words::local(now))
        .into_iter()
        .filter_map(|mut line| {
            if line.about.is_some() && line.about.as_ref() == cause {
                match line.button {
                    Some(Button::Details(_) | Button::Passphrase) => line.text = String::new(),
                    _ => return None,
                }
            }
            Some(line)
        });
    shown.collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use backups_core::ArchiveId;
    use backups_plan::{Good, Why};

    const US: By = By::Us(Schedule::Hourly);

    const NOW: Time = Time(1_804_690_800_000_000_000);

    fn ago(minutes: i64) -> Time {
        Time::from_secs(NOW.secs() - minutes * 60)
    }

    fn fine() -> Status {
        Status {
            tick: ago(2),
            next: Some(ago(-30)),
            last_good: Some(Good {
                time: ago(30),
                archive: ArchiveId([0; 32]),
                files: 10,
                unread: 0,
                unread_folders: 0,
                took: None,
                size: None,
            }),
            ..Status::default()
        }
    }

    fn trouble(what: Problem, minutes: i64) -> Status {
        Status {
            trouble: Some(Trouble {
                what,
                since: ago(minutes),
            }),
            ..fine()
        }
    }

    #[test]
    fn the_four_moods() {
        assert_eq!(mood(&fine(), US, NOW), Mood::Fine);
        let running = Status {
            state: State::Running {
                step: Step::BackingUp,
                files: 0,
                new_bytes: 0,
                left: None,
                read: 0,
                total: 0,
            },
            tick: ago(90),
            ..fine()
        };
        assert_eq!(mood(&running, US, NOW), Mood::Running);
        let waiting = Status {
            state: State::Waiting(Why::Power),
            ..fine()
        };
        assert_eq!(mood(&waiting, US, NOW), Mood::Paused);
        let by_hand = Status {
            next: None,
            tick: ago(90),
            ..fine()
        };
        let by = By::Us(Schedule::Manual);
        assert_eq!(mood(&by_hand, by, NOW), Mood::Fine);
        let dead = Status {
            tick: ago(21),
            ..fine()
        };
        assert_eq!(mood(&dead, US, NOW), Mood::NeedsYou);
        // Hourly backups, and none for more than a day.
        let mut old = fine();
        old.last_good.as_mut().unwrap().time = ago(25 * 60);
        assert_eq!(mood(&old, US, NOW), Mood::NeedsYou);
    }

    /// The large line, the icon and the cards of a status.
    fn shown(status: &Status) -> (String, Mood, Vec<String>) {
        let cards = lines(status, US, NOW).into_iter().map(|l| l.text).collect();
        (headline(status, US, NOW), mood(status, US, NOW), cards)
    }

    fn says(status: &Status, title: &str, cards: &[&str]) {
        let cards = cards.iter().map(|c| c.to_string()).collect();
        assert_eq!(shown(status), (title.into(), Mood::NeedsYou, cards));
    }

    #[test]
    fn a_backup_that_fails_is_told_by_its_cause() {
        for what in [
            (
                Problem::LockUnseen,
                "The backups are locked. If no other program is using them, restart the computer",
            ),
            (
                Problem::ServerRefused,
                "The server does not let this computer in",
            ),
            (Problem::NotYours, "These are not your backups"),
            (Problem::ComputerFull, "This computer\u{2019}s disk is full"),
            (Problem::NoFiles, "No folders are chosen"),
            (
                Problem::WrongPassphrase,
                "The saved recovery key does not open these backups",
            ),
            (Problem::NeedsBorg, "A part of Canopus is missing"),
            (Problem::Settings, "The settings of Canopus cannot be used"),
            (Problem::Failed("x".into()), "Backup failed"),
            (
                Problem::ServerAway { tries: 3 },
                "The server does not answer",
            ),
        ] {
            let status = trouble(what.0, 10);
            assert_eq!(headline(&status, US, NOW), what.1);
            assert_eq!(mood(&status, US, NOW), Mood::NeedsYou);
            // Nothing but the report or the field is left to say under it.
            assert!(lines(&status, US, NOW).iter().all(|l| l.text.is_empty()));
        }
    }

    fn since_last() -> String {
        format!("No backup since {}", words::day(ago(30), NOW))
    }

    #[test]
    fn a_backup_that_is_overdue_is_not_fine() {
        let late = Status {
            overdue: true,
            state: State::Waiting(Why::Disk("Field Disk".into())),
            ..fine()
        };
        says(&late, &since_last(), &["Plug in Field Disk"]);
        let late = Status {
            overdue: true,
            ..trouble(Problem::ServerAway { tries: 1 }, 10)
        };
        says(&late, &since_last(), &[]);
    }

    #[test]
    fn what_is_missing_from_a_backup_is_named() {
        let since = ago(30);
        let gone = |name: &str| Trouble {
            what: Problem::FolderGone(format!("/srv/{name}").into()),
            since,
        };
        let empty = Trouble {
            what: Problem::FolderEmpty {
                folder: "/srv/Photos".into(),
                last: None,
            },
            since,
        };
        let disk = Trouble {
            what: Problem::DiskGone {
                folder: "/srv/Media".into(),
                last: None,
            },
            since,
        };
        let with = |troubles: Vec<Trouble>| {
            let mut status = fine();
            status.set_troubles(troubles);
            status
        };
        let (no_media, no_photos) = ("The disk of Media is not there", "Photos has no files");
        says(
            &with(vec![disk.clone()]),
            "Backed up, except Media",
            &[no_media],
        );
        says(
            &with(vec![disk.clone(), empty.clone()]),
            "Backed up, except Media and Photos",
            &[no_media, no_photos],
        );
        says(
            &with(vec![disk.clone(), empty, gone("Music")]),
            "Backed up, except 3 folders",
            &[no_media, no_photos, "Music is not there"],
        );
        // A backup that fails besides leaves out more than that.
        let refused = Trouble {
            what: Problem::ServerRefused,
            since,
        };
        assert_eq!(
            headline(&with(vec![refused, disk.clone()]), US, NOW),
            "The server does not let this computer in"
        );
        let first = Status {
            last_good: None,
            ..with(vec![disk])
        };
        assert_eq!(headline(&first, US, NOW), "Not backed up yet");
    }

    #[test]
    fn backups_that_are_harmed_are_not_called_good() {
        let status = trouble(Problem::Damaged("x".into()), 10);
        says(&status, "These backups are damaged", &[""]);
        let failed = Problem::TestFailed {
            differ: 2,
            files: 20,
        };
        says(
            &trouble(failed, 10),
            "2 of 20 test files came back wrong",
            &[],
        );
    }
}
