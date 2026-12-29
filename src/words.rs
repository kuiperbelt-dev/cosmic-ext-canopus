//! Dates, sizes and troubles in words.

use backups_core::KeyError;
use backups_plan::network::{ShareKind, Unusable};
use std::path::Path;
use std::time::Duration;

use backups_core::{Difference, Error, Kind, LifeChange, Location, Time, Waiting};
use backups_import::KeyringProblem;
use backups_plan::{Disk, Schedule, clock};
use chrono::{DateTime, Datelike, Local, TimeZone, Timelike};

use crate::fl;
use crate::model::Sizes;

pub fn local(time: Time) -> DateTime<Local> {
    let secs = time.secs();
    let nanos = (time.0 - secs * 1_000_000_000) as u32;
    Local
        .timestamp_opt(secs, nanos)
        .earliest()
        .unwrap_or_default()
}

/// `2:00 PM`, or `14:00` on a 24-hour clock.
pub fn clock_time(time: Time) -> String {
    let t = local(time);
    clock::written(t.hour(), t.minute())
}

/// `Mar 8`, with the year when it is not `now`'s.
pub fn day(time: Time, now: Time) -> String {
    let t = local(time);
    if t.year() == local(now).year() {
        t.format("%b %-d").to_string()
    } else {
        t.format("%b %-d, %Y").to_string()
    }
}

/// How many days before `now` the day of `time` is.
pub fn days_ago(time: Time, now: Time) -> i64 {
    (local(now).date_naive() - local(time).date_naive()).num_days()
}

/// `Today, 2:00 PM`, `Yesterday, 11:00 PM`, `Mar 8, 4:12 PM`
pub fn moment(time: Time, now: Time) -> String {
    let date = match days_ago(time, now) {
        0 => fl!("today"),
        1 => fl!("yesterday"),
        _ => day(time, now),
    };
    format!("{date}, {}", clock_time(time))
}

/// `Monday, March 8, 11:00 PM`: the heading of a backup.
pub fn heading(time: Time, now: Time) -> String {
    let t = local(time);
    let date = if t.year() == local(now).year() {
        t.format("%A, %B %-d")
    } else {
        t.format("%A, %B %-d, %Y")
    };
    format!("{date}, {}", clock_time(time))
}

/// `Mar 8, 11 PM`: goes into the names of restored copies.
pub fn label(time: Time) -> String {
    let t = local(time);
    let clock = if t.minute() == 0 {
        t.format("%-I %p").to_string()
    } else {
        t.format("%-I.%M %p").to_string()
    };
    format!("{}, {clock}", t.format("%b %-d"))
}

/// Decimal units, as COSMIC Files shows them.
pub fn size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1000 {
        return if bytes == 1 {
            "1 byte".into()
        } else {
            format!("{bytes} bytes")
        };
    }
    let mut value = bytes as f64 / 1000.0;
    let mut unit = 0;
    while value >= 999.5 && unit + 1 < UNITS.len() {
        value /= 1000.0;
        unit += 1;
    }
    if value < 9.95 {
        format!("{value:.1} {}", UNITS[unit])
    } else {
        format!("{value:.0} {}", UNITS[unit])
    }
}

/// `120 of 372 GB` while `read` is within `total`, and `132 GB so far` past it.
pub fn amount(read: u64, total: u64) -> String {
    if read > total {
        return fl!("so-far", size = size(read));
    }
    let (read, total) = (size(read), size(total));
    // The unit is said once where both have the same.
    let read = match (read.split_once(' '), total.split_once(' ')) {
        (Some((number, unit)), Some((_, other))) if unit == other => number.to_owned(),
        _ => read,
    };
    fl!("amount-of", read = read, total = total)
}

/// `took 7 minutes`: whole minutes, and from an hour and a half on whole hours.
pub fn took(time: Duration) -> String {
    let minutes: u64 = (time.as_secs() + 30) / 60;
    let hours: u64 = (minutes + 30) / 60;
    match minutes {
        _ if time.as_secs() < 60 => fl!("took-under-a-minute"),
        1..90 => fl!("took-minutes", count = minutes),
        _ => fl!("took-hours", count = hours),
    }
}

/// Where backups are, in plain words: `On nas, in backup/tern`, `On Archive, in Backups-tern`, `In ~/backups`.
/// The address itself goes into a tooltip.
pub fn place(location: &Location, disk: Option<&Disk>) -> String {
    if let Some(disk) = disk {
        let folder = disk.folder.display().to_string();
        let folder = folder.trim_start_matches('/').to_owned();
        return fl!("place-on", name = disk.label.clone(), folder = folder);
    }
    if let Some((host, folder)) = location.server() {
        let name = host.to_owned();
        if folder.is_empty() {
            return fl!("place-server", name = name);
        }
        return fl!("place-on", name = name, folder = folder);
    }
    fl!("place-in", folder = local_folder(location))
}

/// The folder of a place on this computer, below home as `~/`.
fn local_folder(location: &Location) -> String {
    let folder = location
        .url
        .strip_prefix("file://")
        .unwrap_or(&location.url);
    let home = std::env::var("HOME").ok().filter(|h| h.len() > 1);
    let below = home.and_then(|home| folder.strip_prefix(&home)?.strip_prefix('/'));
    below.map_or_else(|| folder.to_owned(), |below| format!("~/{below}"))
}

/// A place as a name and, under it, where in it: the disk or server and the folder, or a folder and what it is in.
pub fn place_parts(location: &Location, disk: Option<&Disk>) -> (String, String) {
    if let Some(disk) = disk {
        let folder = disk.folder.display().to_string();
        return (
            disk.label.clone(),
            folder.trim_start_matches('/').to_owned(),
        );
    }
    if let Some((host, folder)) = location.server() {
        return (host.to_owned(), folder);
    }
    let folder = local_folder(location);
    match folder.trim_end_matches('/').rsplit_once('/') {
        Some((parent, name)) => (name.to_owned(), parent.to_owned()),
        None => (folder, String::new()),
    }
}

/// How often the schedule backs up.
pub fn often(schedule: Schedule) -> String {
    match schedule {
        Schedule::Hourly => fl!("every-hour"),
        Schedule::Daily { .. } => fl!("every-day"),
        Schedule::Weekly { .. } => fl!("every-week"),
        Schedule::Manual => fl!("by-hand"),
    }
}

/// How often another program backs up, by its own schedule. `None` for one that is off or not understood.
pub fn their_often(schedule: &backups_import::Schedule) -> Option<String> {
    use backups_import::{Schedule, Unit};
    Some(match schedule {
        Schedule::Every { count, unit } => {
            let count = *count as usize;
            match unit {
                Unit::Minutes => fl!("every-minutes", count = count),
                Unit::Hours => fl!("every-hours", count = count),
                Unit::Days => fl!("every-days", count = count),
                Unit::Weeks => fl!("every-weeks", count = count),
            }
        }
        Schedule::DailyAt { hour, minute } => {
            let time = clock::written((*hour).into(), (*minute).into());
            fl!("every-day-at", time = time)
        }
        Schedule::Off | Schedule::Unknown(_) => return None,
    })
}

/// `today at 3:04 AM`, `yesterday at 11:00 PM`, `on Mar 8`: inside a sentence.
pub fn when_in_words(time: Time, now: Time) -> String {
    match days_ago(time, now) {
        0 => fl!("today-at", time = clock_time(time)),
        1 => fl!("yesterday-at", time = clock_time(time)),
        _ => fl!("on-day", day = day(time, now)),
    }
}

/// The size of a chosen folder while and after it is measured. `None` when it is not known at the end.
pub fn root_size(sizes: Option<&Sizes>, root: &Path) -> Option<String> {
    let found = sizes.and_then(|s| s.root(root));
    if sizes.is_some_and(|s| !s.counting(root)) {
        return found.map(size);
    }
    Some(match found.filter(|bytes| *bytes > 0) {
        Some(bytes) => fl!("counting-so-far", size = size(bytes)),
        None => fl!("counting"),
    })
}

/// `1,204,310`
pub fn count(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// What could not be read: `all` counts the files and the folders.
pub fn unread(all: u64, folders: u64) -> String {
    let files = all.saturating_sub(folders);
    match (files, folders) {
        (_, 0) => fl!("unread", count = files, number = count(files)),
        (0, _) => fl!("unread-folders", count = folders, number = count(folders)),
        _ => fl!(
            "unread-both",
            files = files,
            number = count(files),
            folders = folders,
            foldernumber = count(folders)
        ),
    }
}

pub fn difference(difference: Difference) -> String {
    match difference {
        Difference::Same => fl!("same-as-now"),
        Difference::ChangedSince => fl!("changed-since"),
        Difference::DeletedSince => fl!("deleted-since"),
        Difference::NewSince => fl!("new-since"),
        Difference::Unreadable => fl!("cannot-compare"),
    }
}

pub fn life_change(change: LifeChange) -> String {
    match change {
        LifeChange::AlreadyThere => fl!("life-already-there"),
        LifeChange::Added => fl!("life-added"),
        LifeChange::Changed => fl!("life-changed"),
        LifeChange::Touched => fl!("life-touched"),
        LifeChange::Permissions => fl!("life-permissions"),
        LifeChange::Replaced => fl!("life-replaced"),
        LifeChange::Deleted => fl!("life-deleted"),
    }
}

pub fn kind(kind: Kind) -> String {
    match kind {
        Kind::Folder => fl!("kind-folder"),
        Kind::File => fl!("kind-file"),
        Kind::Symlink => fl!("kind-link"),
        Kind::Other => fl!("kind-other"),
    }
}

/// A trouble as the window shows it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub title: String,
    pub text: String,
    /// The words of the program that failed. Shown on request, never logged.
    pub detail: Option<String>,
    /// Typing a passphrase can help.
    pub ask_passphrase: bool,
    /// Reading with the plain borg command can, once the user says so.
    pub slow: bool,
    /// A backup was removed from the repository meanwhile; reading the list again brings the screen up to date.
    pub gone: bool,
    /// What can be done here about a server that does not let this computer in yet.
    pub server: Option<Box<ServerHelp>>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerHelp {
    pub url: String,
    /// The key of a server that is new here. `None`: it did not take this computer's key.
    pub new_key: Option<backups_core::HostKey>,
}

impl Problem {
    pub fn new(title: String, text: String) -> Problem {
        Problem {
            title,
            text,
            detail: None,
            ask_passphrase: false,
            slow: false,
            gone: false,
            server: None,
        }
    }
}

impl From<&Error> for Problem {
    fn from(error: &Error) -> Problem {
        let mut detail = None;
        let mut ask_passphrase = false;
        let slow = matches!(error, Error::ModulesUnusable { .. });
        let gone = matches!(error, Error::NoSuchArchive(_));
        let (title, text) = match error {
            Error::BorgMissing => (fl!("borg-missing"), fl!("borg-missing-text")),
            Error::BorgUnsupported { .. } => (fl!("borg-old"), fl!("borg-old-text")),
            Error::ModulesUnusable { why, .. } => {
                detail = Some(why.clone());
                (fl!("borg-unusable"), fl!("borg-unusable-text"))
            }
            Error::ServerAway { detail: d } => {
                detail = Some(d.clone());
                (fl!("no-connection"), fl!("no-connection-text"))
            }
            Error::ServerRefused { detail: d } => {
                detail = Some(d.clone());
                (fl!("refused"), fl!("refused-text"))
            }
            Error::ServerUnknown { detail: d } => {
                detail = Some(d.clone());
                (fl!("server-unknown"), fl!("server-unknown-text"))
            }
            Error::ServerFolderNotAllowed { folder, detail: d } => {
                detail = Some(d.clone());
                let text = match folder.as_str() {
                    "" => fl!("server-folder-not-allowed-unnamed"),
                    folder => fl!("server-folder-not-allowed-text", folder = folder),
                };
                (fl!("server-folder-not-allowed"), text)
            }
            Error::ServerWithoutBorg { detail: d } => {
                detail = Some(format!("{}\n{d}", fl!("server-not-ready-install-details")));
                (
                    fl!("server-not-ready-unnamed"),
                    fl!("server-not-ready-install"),
                )
            }
            Error::ServerBorgTooOld { detail: d } => {
                detail = Some(format!("{}\n{d}", fl!("server-not-ready-update-details")));
                (
                    fl!("server-not-ready-unnamed"),
                    fl!("server-not-ready-update"),
                )
            }
            Error::NoPermission { detail: d } => {
                detail = Some(d.clone());
                (
                    fl!("folder-no-permission"),
                    fl!("folder-no-permission-text"),
                )
            }
            Error::Busy => (fl!("busy"), fl!("busy-text")),
            Error::NotThere => (fl!("not-there"), fl!("not-there-text")),
            Error::NotARepository { detail: d } => {
                detail = Some(d.clone());
                (fl!("not-backups"), fl!("not-backups-text"))
            }
            Error::PassphraseNeeded => {
                ask_passphrase = true;
                (fl!("passphrase-needed"), String::new())
            }
            Error::PassphraseWrong => {
                ask_passphrase = true;
                (fl!("passphrase-wrong"), String::new())
            }
            Error::PassphraseUnavailable { .. } => {
                ask_passphrase = true;
                match KeyringProblem::of(error) {
                    Some(KeyringProblem::NoService) => {
                        (fl!("keyring-none"), fl!("keyring-none-text"))
                    }
                    _ => (fl!("keyring-locked"), fl!("keyring-locked-text")),
                }
            }
            Error::KeyMissing => (fl!("key-missing"), fl!("key-missing-text")),
            Error::NotTrusted { detail: d } => {
                detail = Some(d.clone());
                (fl!("not-trusted"), fl!("not-trusted-text"))
            }
            Error::Damaged { detail: d } => {
                detail = Some(d.clone());
                (fl!("damaged"), fl!("damaged-text"))
            }
            Error::NeedsRecovery => (fl!("unfinished"), fl!("unfinished-text")),
            Error::NoSuchArchive(_) => (fl!("backup-gone"), fl!("backup-gone-text")),
            Error::IndexNewer => (fl!("index-newer"), fl!("index-newer-text")),
            other => {
                detail = Some(other.to_string());
                (fl!("went-wrong"), fl!("went-wrong-text"))
            }
        };
        Problem {
            title,
            text,
            detail,
            ask_passphrase,
            slow,
            gone,
            server: None,
        }
    }
}

/// The title for a server that lacks what backups need, by its name.
pub fn server_not_ready(name: &str) -> String {
    fl!("server-not-ready", name = name)
}

/// For when the folder of connected servers is broken and could not be repaired.
pub fn network_folders_broken() -> Problem {
    Problem::new(
        fl!("network-folders-broken"),
        fl!("network-folders-broken-text"),
    )
}

/// For once the folder of connected servers works again.
pub fn network_folders_repaired() -> Problem {
    Problem::new(
        fl!("network-folders-repaired"),
        fl!("network-folders-repaired-text"),
    )
}

/// A connected share that backups cannot go to.
pub fn share_refused(kind: ShareKind) -> Problem {
    let title = match kind {
        ShareKind::Smb => fl!("share-windows"),
        ShareKind::Other => fl!("share-device"),
        ShareKind::Nfs | ShareKind::Webdav | ShareKind::Ftp | ShareKind::Afp => fl!("share-other"),
    };
    Problem::new(title, fl!("share-text"))
}

/// A folder of a connected server whose name cannot be used.
pub fn unusable(why: Unusable) -> Problem {
    match why {
        Unusable::Host | Unusable::User | Unusable::Port => {
            Problem::new(fl!("address-unusable"), fl!("address-unusable-text"))
        }
        Unusable::Folder => Problem::new(fl!("folder-unusable"), fl!("folder-unusable-text")),
    }
}

/// What is asked before network folders are repaired while servers are connected.
pub fn network_folders_ask() -> Problem {
    Problem::new(fl!("network-folders-ask"), fl!("network-folders-ask-text"))
}

/// What is asked before this computer is set up on a server with its password.
pub fn set_up_server(server: &str) -> Problem {
    let text = fl!("set-up-server-text", server = server);
    Problem::new(fl!("set-up-server"), text)
}

/// For a server that lets this computer in only with a key that the SSH agent holds.
pub fn only_unlocked(server: &str) -> Problem {
    let text = fl!("only-unlocked-text", server = server);
    Problem::new(fl!("only-unlocked"), text)
}

/// Why this computer was not set up on the server.
pub fn key_error(error: &KeyError) -> Problem {
    let (title, text, detail) = match error {
        KeyError::Server(e) => return Problem::from(e),
        KeyError::JumpAlike => (fl!("password-unsafe"), fl!("password-unsafe-text"), None),
        KeyError::AsksForMore => (fl!("code-needed"), fl!("code-needed-text"), None),
        KeyError::WrongPassword => (fl!("password-wrong"), fl!("password-wrong-text"), None),
        KeyError::NoPasswordLogin => (fl!("password-none"), fl!("password-none-text"), None),
        KeyError::NotWritable => (
            fl!("not-added"),
            fl!("not-added-text"),
            Some(fl!("not-added-details")),
        ),
        KeyError::OtherPath => (fl!("other-path"), fl!("other-path-text"), None),
        KeyError::FolderName => (fl!("folder-unusable"), fl!("folder-unusable-text"), None),
        KeyError::Full => (fl!("not-added"), fl!("not-added-full-text"), None),
        KeyError::NoShell(said) => (
            fl!("no-commands"),
            fl!("no-commands-text"),
            Some(said.clone()),
        ),
        KeyError::StillRefused => (
            fl!("added-refused"),
            fl!("added-refused-text"),
            Some(fl!("added-refused-details")),
        ),
        KeyError::Local(e) => (
            fl!("not-set-up"),
            fl!("not-set-up-text"),
            Some(e.to_string()),
        ),
    };
    Problem {
        detail,
        ..Problem::new(title, text)
    }
}

/// Why nothing is being read, in one line.
pub fn waiting(why: Waiting) -> String {
    match why {
        Waiting::Backup => fl!("waiting-backup"),
        Waiting::LeftLock => fl!("waiting-left-lock"),
        Waiting::Due => fl!("waiting-due"),
    }
}
