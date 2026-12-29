//! What an import finds.

use std::fmt;
use std::path::PathBuf;

use backups_core::Location;
use serde::{Deserialize, Serialize};

/// Another program that makes backups.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[non_exhaustive]
pub enum Program {
    /// The one whose settings can be taken over.
    Vorta,
    Pika,
    DejaDup,
    Borgmatic,
}

impl Program {
    pub fn name(self) -> &'static str {
        match self {
            Program::Vorta => "Vorta",
            Program::Pika => "Pika Backup",
            Program::DejaDup => "Déjà Dup",
            Program::Borgmatic => "borgmatic",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Install {
    Package,
    Flatpak,
}

/// The folders of the user that are looked at.
#[derive(Clone, Debug)]
pub struct Homes {
    pub home: PathBuf,
    /// `XDG_DATA_HOME`.
    pub data: PathBuf,
    /// `XDG_CONFIG_HOME`.
    pub config: PathBuf,
    /// Where `/etc`, `/usr`, `/var` and `/proc` are: `/`, unless a test or a tool makes up a computer.
    pub root: PathBuf,
    /// Where private copies are made while reading. They are removed again.
    pub scratch: PathBuf,
}

impl Homes {
    /// From `HOME`, `XDG_DATA_HOME` and `XDG_RUNTIME_DIR`. `None` without a home folder.
    pub fn from_env() -> Option<Homes> {
        let var = |name| {
            std::env::var_os(name)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
        };
        let home = var("HOME")?;
        let data = var("XDG_DATA_HOME").unwrap_or_else(|| home.join(".local/share"));
        let scratch = var("XDG_RUNTIME_DIR").unwrap_or_else(|| home.join(".cache"));
        let config = var("XDG_CONFIG_HOME").unwrap_or_else(|| home.join(".config"));
        let root = var("BACKUPS_ROOT").unwrap_or_else(|| "/".into());
        Some(Homes {
            home,
            config,
            root,
            data,
            scratch,
        })
    }
}

/// Settings of another program, found on this computer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Source {
    pub program: Program,
    pub install: Install,
    /// The settings file.
    pub path: PathBuf,
}

/// Everything read from one program.
#[derive(Clone, Debug)]
pub struct Imported {
    pub source: Source,
    pub profiles: Vec<Profile>,
    /// Repositories no profile uses.
    pub unused: Vec<Location>,
}

/// One set of settings: a repository, what goes into it and when.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub name: String,
    /// `None` when the profile has no repository, or one with an address that cannot be used.
    pub location: Option<Location>,
    /// The other program's name for the repository. May be empty.
    pub repository_name: String,
    /// `None` when the program does not say.
    pub encrypted: Option<bool>,
    pub folders: Vec<PathBuf>,
    /// The name new backups got, such as `{hostname}-{now:%Y-%m-%d-%H%M%S}`.
    pub archive_name: String,
    /// As borg's `--compression` takes it. Empty when the program's cannot be used.
    pub compression: String,
    pub schedule: Schedule,
    pub keep: Keep,
    /// To show only: nothing is excluded by this app yet.
    pub exclusions: Exclusions,
    pub not_taken: Vec<NotTaken>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Schedule {
    Off,
    Every {
        count: u32,
        unit: Unit,
    },
    DailyAt {
        hour: u8,
        minute: u8,
    },
    /// A kind of schedule this app does not know, as stored.
    Unknown(String),
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Unit {
    Minutes,
    Hours,
    Days,
    Weeks,
}

/// Which old backups are kept.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Keep {
    /// Whether old backups are removed at all.
    pub remove_old: bool,
    pub hourly: u32,
    pub daily: u32,
    pub weekly: u32,
    pub monthly: u32,
    pub yearly: u32,
    /// Everything this young is kept, such as `10H`.
    pub within: Option<String>,
    /// Only backups whose name starts like this are removed.
    pub prefix: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Exclusions {
    /// Patterns the user added.
    pub custom: Vec<Rule>,
    /// The lines of the free text field, without comments.
    pub patterns: Vec<String>,
    pub presets: Vec<Preset>,
    /// Folders holding a file of this name are left out.
    pub if_present: Vec<Rule>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rule {
    pub text: String,
    pub enabled: bool,
}

/// A named group of patterns that came with the other program.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Preset {
    /// How the other program stores it.
    pub id: String,
    /// `None` when this app does not know the preset.
    pub name: Option<String>,
    pub patterns: Vec<String>,
    pub enabled: bool,
}

/// A setting that stays behind.
#[derive(Clone, PartialEq, Eq)]
pub enum NotTaken {
    /// Extra borg arguments, one word each.
    Argument(String),
    /// The extra arguments could not be split into words.
    Arguments,
    /// A program path on the server with characters this app does not pass on.
    RemotePath,
    /// An SSH key that is not a plain file name in `~/.ssh`.
    SshKey,
    /// The repository address cannot be used.
    Address,
    NoRepository,
    CommandBeforeBackup,
    CommandAfterBackup,
    /// Options or a command added to `borg create`.
    CreateCommand,
    Compression(String),
}

/// Arguments can hold secrets, so they are not printed.
impl fmt::Debug for NotTaken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            NotTaken::Argument(_) => "Argument(..)",
            NotTaken::Arguments => "Arguments",
            NotTaken::RemotePath => "RemotePath",
            NotTaken::SshKey => "SshKey",
            NotTaken::Address => "Address",
            NotTaken::NoRepository => "NoRepository",
            NotTaken::CommandBeforeBackup => "CommandBeforeBackup",
            NotTaken::CommandAfterBackup => "CommandAfterBackup",
            NotTaken::CreateCommand => "CreateCommand",
            NotTaken::Compression(_) => "Compression(..)",
        })
    }
}

/// Why settings could not be read.
#[derive(Debug)]
#[non_exhaustive]
pub enum ImportError {
    /// Written by a version of the program this app does not know.
    UnknownSchema {
        program: Program,
        found: i64,
        known: i64,
    },
    /// The file is not the program's settings, or is damaged.
    Unreadable(String),
    /// The program kept writing while the file was copied.
    Changing,
    Io(std::io::Error),
}

impl fmt::Display for ImportError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ImportError::UnknownSchema { program, .. } => write!(
                f,
                "this version of {} is too new to bring over",
                program.name()
            ),
            ImportError::Unreadable(_) => write!(f, "the settings cannot be read"),
            ImportError::Changing => write!(f, "the settings are being changed; try again"),
            ImportError::Io(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for ImportError {}

impl From<std::io::Error> for ImportError {
    fn from(e: std::io::Error) -> Self {
        ImportError::Io(e)
    }
}
