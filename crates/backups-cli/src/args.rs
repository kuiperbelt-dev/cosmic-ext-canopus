//! The command line in parts.

use std::ffi::OsString;
use std::os::fd::{FromRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::PathBuf;

use backups_core::{BackupPath, Location};

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Index,
    Archives,
    Ls { backup: String, folder: BackupPath },
    Versions(BackupPath),
    Find(String),
    Changes(BackupPath),
    Cat { backup: String, file: BackupPath },
    Info,
    Help,
    Version,
}

#[derive(Debug)]
pub struct Args {
    pub command: Command,
    pub location: Location,
    pub series: Option<String>,
    pub passphrase_fd: Option<RawFd>,
    pub data: Option<PathBuf>,
    pub limit: Option<usize>,
    pub folder: BackupPath,
    pub plain: bool,
    pub allow_ssh: bool,
}

pub fn parse(words: impl Iterator<Item = OsString>) -> Result<Args, String> {
    let mut args = Args {
        command: Command::Help,
        location: Location::default(),
        series: None,
        passphrase_fd: None,
        data: None,
        limit: None,
        folder: BackupPath::root(),
        plain: false,
        allow_ssh: false,
    };
    let mut repo = std::env::var("BACKUPS_REPO").ok();
    let mut rest: Vec<OsString> = Vec::new();
    let mut words = words;
    while let Some(word) = words.next() {
        let option = word
            .to_str()
            .filter(|w| w.starts_with("--"))
            .unwrap_or_default()
            .to_string();
        let mut value = || words.next().ok_or(format!("{option} needs a value"));
        match option.as_str() {
            "" => rest.push(word),
            // Everything after it is a name, even if it looks like an option.
            "--" => rest.extend(words.by_ref()),
            "--help" => return Ok(args),
            "--version" => {
                args.command = Command::Version;
                return Ok(args);
            }
            "--repo" => repo = Some(text(value()?)?),
            "--series" => args.series = Some(text(value()?)?),
            "--passphrase-fd" => args.passphrase_fd = Some(number(value()?)?),
            "--ssh-key" => args.location.ssh_key = Some(value()?.into()),
            "--ssh-command" => args.location.ssh_command = Some(text(value()?)?),
            "--remote-borg" => args.location.remote_borg = Some(text(value()?)?),
            "--data" => args.data = Some(value()?.into()),
            "--limit" => args.limit = Some(number(value()?)?),
            "--in" => args.folder = BackupPath::new(value()?.as_bytes()),
            "--plain" => args.plain = true,
            "--allow-ssh" => args.allow_ssh = true,
            _ => return Err(format!("there is no option {option}")),
        }
    }
    let mut rest = rest.into_iter();
    let Some(command) = rest.next() else {
        return Err("a command is missing".into());
    };
    let path = |w: Option<OsString>| w.map(|w| BackupPath::new(w.as_bytes()));
    let missing = |what: &str| format!("{what} is missing");
    args.command = match command.to_str().unwrap_or_default() {
        "index" => Command::Index,
        "archives" => Command::Archives,
        "ls" => Command::Ls {
            backup: text(rest.next().ok_or(missing("the backup"))?)?,
            folder: path(rest.next()).unwrap_or_default(),
        },
        "versions" => Command::Versions(path(rest.next()).ok_or(missing("the path"))?),
        "find" => {
            let words: Vec<String> = rest.by_ref().map(text).collect::<Result<_, _>>()?;
            if words.is_empty() {
                return Err(missing("a word"));
            }
            Command::Find(words.join(" "))
        }
        "changes" => Command::Changes(path(rest.next()).unwrap_or_default()),
        "cat" => Command::Cat {
            backup: text(rest.next().ok_or(missing("the backup"))?)?,
            file: path(rest.next()).ok_or(missing("the file"))?,
        },
        "info" => Command::Info,
        other => return Err(format!("there is no command `{other}`")),
    };
    if rest.next().is_some() {
        return Err("there are too many words".into());
    }
    args.location.url = repo.filter(|r| !r.is_empty()).ok_or(missing("--repo"))?;
    if !args.location.is_remote() && !args.location.url.starts_with("file://") {
        // The same folder is the same index, wherever this is called from.
        let full = std::path::absolute(&args.location.url).map_err(|e| e.to_string())?;
        args.location.url = text(full.into_os_string())?;
    }
    Ok(args)
}

fn text(word: OsString) -> Result<String, String> {
    String::from_utf8(word.into_vec()).map_err(|_| "a word is not text".to_string())
}

fn number<T: std::str::FromStr>(word: OsString) -> Result<T, String> {
    let word = text(word)?;
    word.parse()
        .map_err(|_| format!("`{word}` is not a number"))
}

/// The open file with the passphrase. Call once.
pub fn passphrase_fd(args: &Args) -> std::io::Result<Option<OwnedFd>> {
    let Some(fd) = args.passphrase_fd else {
        return Ok(None);
    };
    // SAFETY: only asks about the number.
    if fd < 0 || unsafe { libc::fcntl(fd, libc::F_GETFD) } < 0 {
        return Err(std::io::Error::other(
            "the file for the passphrase is not open",
        ));
    }
    if fd < 3 {
        // Input, output and messages stay open: otherwise the next file gets that number, and starting a program goes
        // wrong.
        // SAFETY: makes a new number for the open file, which belongs to nobody else.
        let new = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 3) };
        if new < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: as above.
        return Ok(Some(unsafe { OwnedFd::from_raw_fd(new) }));
    }
    // SAFETY: open, and given to this program for this one use.
    Ok(Some(unsafe { OwnedFd::from_raw_fd(fd) }))
}
