//! The lines on the Overview that say what is wrong or waited for, with their buttons, or how long a running backup has
//! left. The applet and the notifications say the first.

use std::path::{Path, PathBuf};
use std::time::Duration;

use backups_core::{ArchiveId, Time};
use chrono::{DateTime, TimeZone};

use backups_import::Program;

use crate::{APP_NAME, Held, Problem, State, Status, Trouble, Why};

/// What can be done about a line. Each has what it is about, so that the answer is to what was read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Button {
    KeepFewer,
    ChoosePlace,
    StopBackingUp(PathBuf),
    /// That backup may have so few files.
    FewerIsFine(ArchiveId),
    /// `It should be empty` and `Stop backing it up`, for a folder without files. With the time of its last backup.
    EmptyFolder(PathBuf, Option<Time>),
    /// The disk of this folder comes and goes: `Set::may_be_away`.
    MayBeAway(PathBuf),
    /// Says yes to the rule for keeping: `Set::keep_confirmed`.
    /// How many wait.
    RemoveOld(u32),
    /// These backups are left out of the rule: `Set::not_counted`.
    DoNotCount(Vec<ArchiveId>),
    Unlock,
    /// A field for the passphrase.
    Passphrase,
    /// Borg's words.
    Details(String),
    /// `Open Vorta` and `Let Vorta do it`.
    Vorta,
    /// Opens the other program.
    Open(Program),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Line {
    pub text: String,
    pub button: Option<Button>,
    /// The trouble it tells, if it is one.
    pub about: Option<Problem>,
}

impl Line {
    pub fn new(text: impl Into<String>, button: Option<Button>) -> Line {
        Line {
            text: text.into(),
            button,
            about: None,
        }
    }
}

/// That another program backs up to the same place, with how to stop it there.
pub fn uses_the_same(program: Program) -> Line {
    let name = program.name();
    let (how, button) = match program {
        Program::Vorta => (
            "In Vorta: Schedule, then Manual only".to_owned(),
            Some(Button::Vorta),
        ),
        Program::Borgmatic => ("Turn off its timer".to_owned(), None),
        _ => (
            "Turn off its schedule there".to_owned(),
            Some(Button::Open(program)),
        ),
    };
    Line::new(format!("{name} uses the same backups. {how}"), button)
}

/// The first of `lines`, for where there is room for one.
pub fn line<Tz: TimeZone>(status: &Status, now: DateTime<Tz>) -> Option<Line>
where
    Tz::Offset: std::fmt::Display,
{
    lines(status, now).into_iter().next()
}

/// All there is to say, the most urgent first. Nothing that is wrong and nothing that waits for an answer hides another.
pub fn lines<Tz: TimeZone>(status: &Status, now: DateTime<Tz>) -> Vec<Line>
where
    Tz::Offset: std::fmt::Display,
{
    let mut lines = Vec::new();
    if let State::Held(program) = status.state {
        lines.push(uses_the_same(program));
    }
    let (urgent, others): (Vec<_>, Vec<_>) = status.troubles().partition(|t| {
        matches!(
            t.what,
            Problem::Damaged(_)
                | Problem::TestFailed { .. }
                | Problem::FarFewer(_)
                | Problem::WrongPassphrase
                | Problem::NotYours
        )
    });
    lines.extend(urgent.iter().filter_map(|t| said(t, status, &now)));
    let waits = match &status.state {
        State::Running { left, .. } => left.map(|left| Line::new(time_left(left), None)),
        State::Waiting(Why::Disk(label)) => Some(Line::new(format!("Plug in {label}"), None)),
        State::Waiting(Why::Power) => Some(Line::new("Waiting for power", None)),
        State::Waiting(Why::Network) => Some(Line::new(
            "Waiting for a connection without a data limit",
            None,
        )),
        State::Waiting(Why::Keyring) => Some(Line::new(
            "Waiting for saved passwords to be unlocked",
            Some(Button::Unlock),
        )),
        State::Idle | State::Held(_) => None,
    };
    // How the last run ended says little about the next one while that is under way or held up.
    let over = waits.is_some() || matches!(status.state, State::Held(_) | State::Running { .. });
    lines.extend(waits);
    let mut held = match status.state {
        State::Running { .. } => Vec::new(),
        _ => held_lines(status, &now),
    };
    for trouble in others.iter().filter(|t| !(over && of_a_run(&t.what))) {
        if trouble.what == Problem::DiskFull {
            // The disk stays full until these are answered.
            lines.append(&mut held);
        }
        lines.extend(said(trouble, status, &now));
    }
    lines.append(&mut held);
    lines
}

/// Whether it is how a run ended, and not how the backups or the chosen folders are.
fn of_a_run(what: &Problem) -> bool {
    !matches!(
        what,
        Problem::FolderGone(_)
            | Problem::FolderEmpty { .. }
            | Problem::DiskGone { .. }
            | Problem::Unchecked(_)
            | Problem::Settings
    )
}

fn local<Tz: TimeZone>(time: Time, now: &DateTime<Tz>) -> DateTime<Tz> {
    DateTime::from_timestamp(time.secs(), 0)
        .unwrap_or_default()
        .with_timezone(&now.timezone())
}

/// What is said of one trouble. `None` for what is not worth it yet.
fn said<Tz: TimeZone>(trouble: &Trouble, status: &Status, now: &DateTime<Tz>) -> Option<Line>
where
    Tz::Offset: std::fmt::Display,
{
    let day = |time: Time| local(time, now).format("%b %-d");
    let mut button = None;
    let text = match &trouble.what {
        Problem::Stopped => "Backup stopped".into(),
        Problem::Locked if now.timestamp() - trouble.since.secs() >= 24 * 3600 => {
            let since = day(trouble.since);
            format!("The backups have been locked since {since}")
        }
        Problem::Locked => "Another program is using the backups".into(),
        Problem::LockUnseen => {
            "The backups are locked. If no other program is using them, restart the computer".into()
        }
        Problem::ServerAway { tries } if *tries < 3 => return None,
        Problem::ServerAway { .. } => "The server does not answer".into(),
        Problem::ServerRefused => "The server does not let this computer in".into(),
        Problem::ServerUnknown(details) => {
            button = Some(Button::Details(details.clone()));
            "The server\u{2019}s identity could not be checked".into()
        }
        Problem::ServerFolder(details) => {
            button = Some(Button::Details(details.clone()));
            "The server does not allow this folder".into()
        }
        Problem::ServerWithoutBorg => {
            button = Some(Button::Details("Install BorgBackup on the server.".into()));
            "The server cannot take backups yet. Something has to be installed on it first".into()
        }
        Problem::ServerBorgTooOld => {
            button = Some(Button::Details("Update BorgBackup on the server.".into()));
            "The server cannot take backups yet. Something on it has to be updated first".into()
        }
        Problem::NoPermission => {
            "No permission to use the backup folder, or its disk is full".into()
        }
        Problem::NotYours => {
            button = Some(Button::ChoosePlace);
            "These are not your backups".into()
        }
        Problem::DiskFull => {
            // Keeping fewer helps only when something may be removed.
            let held = status.held.iter().any(|h| *h != Held::Changed);
            button = (!held).then_some(Button::KeepFewer);
            "The backup disk is full".into()
        }
        Problem::ComputerFull => "This computer\u{2019}s disk is full".into(),
        Problem::FolderGone(folder) => {
            button = Some(Button::StopBackingUp(folder.clone()));
            format!("{} is not there", name(folder))
        }
        Problem::FolderEmpty { folder, last } => {
            button = Some(Button::EmptyFolder(folder.clone(), *last));
            let mut text = format!("{} has no files", name(folder));
            if let Some(last) = last {
                text.push_str(&format!(". The backup of {} has them", day(*last)));
            }
            text
        }
        Problem::DiskGone { folder, last } => {
            button = Some(Button::MayBeAway(folder.clone()));
            let mut text = format!("The disk of {} is not there", name(folder));
            if let Some(last) = last {
                text.push_str(&format!(". The backup of {} has its files", day(*last)));
            }
            text
        }
        Problem::NoFiles => "No folders are chosen".into(),
        Problem::Unchecked(since) => {
            format!("The backups have not been checked since {}", day(*since))
        }
        Problem::FarFewer(id) => {
            button = Some(Button::FewerIsFine(*id));
            "This backup has far fewer files than the last".into()
        }
        Problem::WrongPassphrase => {
            button = Some(Button::Passphrase);
            "The saved recovery key does not open these backups".into()
        }
        Problem::Damaged(details) => {
            button = Some(Button::Details(details.clone()));
            "These backups are damaged".into()
        }
        Problem::TestFailed { differ, files } => {
            format!("{differ} of {files} test files came back wrong")
        }
        Problem::NeedsBorg => "A part of Canopus is missing".into(),
        Problem::Settings => format!("The settings of {APP_NAME} cannot be used"),
        Problem::Failed(details) => {
            button = Some(Button::Details(details.clone()));
            "Backup failed".into()
        }
        Problem::Other(_) => "Backup failed".into(),
    };
    Some(Line {
        about: Some(trouble.what.clone()),
        ..Line::new(text, button)
    })
}

/// Why old backups stay, where no trouble says so.
fn held_lines<Tz: TimeZone>(status: &Status, now: &DateTime<Tz>) -> Vec<Line>
where
    Tz::Offset: std::fmt::Display,
{
    let line = |held: &Held| match held {
        Held::Unconfirmed(count) => Some(Line::new(
            format!("{count} old backups wait to be removed"),
            Some(Button::RemoveOld(*count)),
        )),
        Held::Clock(newest) => {
            let date = local(*newest, now).format("%b %-d, %Y");
            let ahead = Some(status.ahead.clone()).filter(|a| !a.is_empty());
            Some(Line::new(
                format!("Old backups are kept: one is dated {date}"),
                ahead.map(Button::DoNotCount),
            ))
        }
        Held::Failed => Some(Line::new("Old backups could not be removed", None)),
        Held::Changed | Held::FarFewer | Held::Damaged => None,
    };
    status.held.iter().filter_map(line).collect()
}

/// The last part of a path.
pub fn name(folder: &Path) -> std::borrow::Cow<'_, str> {
    folder
        .file_name()
        .unwrap_or(folder.as_os_str())
        .to_string_lossy()
}

/// Whole minutes, and from an hour and a half on whole hours.
pub fn time_left(left: Duration) -> String {
    let minutes = (left.as_secs() + 30) / 60;
    match minutes {
        _ if left.as_secs() < 60 => "Less than a minute left".into(),
        1 => "About 1 minute left".into(),
        60 => "About 1 hour left".into(),
        2..=90 => format!("About {minutes} minutes left"),
        91..=1440 => format!("About {} hours left", (minutes + 30) / 60),
        _ => "More than a day left".into(),
    }
}
