//! Why something could not be done, by cause, so that the window can say what to do about it.

use std::fmt;

use crate::ArchiveId;

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// `borg` is not installed.
    BorgMissing,
    /// The installed borg cannot read these backups (borg 2, or older than 1.2).
    BorgUnsupported { version: String },
    /// Borg's modules cannot be used, because of `why`: this borg is not a version the reader was tested with, or not a
    /// Python program, or the reader does not start. Nothing was read. `Session::use_command` allows the plain `borg`
    /// command in their place. Tell the user before what that means: it is slower, it holds borg's lock for as long as
    /// each call takes, and borg itself removes locks whose process it does not see on this computer, also that of a
    /// backup in a container.
    ModulesUnusable { borg: String, why: String },
    /// The repository is reached over SSH and `Session::allow_ssh` was not called. Nothing was started.
    SshNotAllowed,
    /// The server did not answer, or the connection broke.
    ServerAway { detail: String },
    /// The server refused the connection: SSH key, host key or user.
    ServerRefused { detail: String },
    /// The server's host key is not known here, or is another than the known one.
    ServerUnknown { detail: String },
    /// The server lets this computer in and has no `borg` to run.
    ServerWithoutBorg { detail: String },
    /// The borg on the server is too old for this one.
    ServerBorgTooOld { detail: String },
    /// The server lets this computer in, but not into `folder`: its `borg serve` is restricted to others. `folder` is
    /// empty when borg did not name it.
    ServerFolderNotAllowed { folder: String, detail: String },
    /// The files may not be read or changed by this account, or no lock can be made there.
    NoPermission { detail: String },
    /// Another program holds the repository, for longer than the caller wanted to wait. Or a program that was killed left
    /// its lock; the next backup removes that.
    Busy,
    /// The repository has a lock with this computer's name, of a process that is not seen here: of a program in a
    /// container that is at work, or of one that crashed. Borg would remove it, so nothing was started.
    LockUnseen,
    /// There is no repository at this place.
    NotThere,
    /// There is something at this place, but not a borg 1 repository.
    NotARepository { detail: String },
    /// The repository needs a passphrase and the source had none.
    PassphraseNeeded,
    /// The passphrase does not open this repository.
    PassphraseWrong,
    /// The source of the passphrase cannot answer now, such as a locked keyring.
    PassphraseUnavailable { detail: String },
    /// The key of a keyfile repository is not on this computer.
    KeyMissing,
    /// Borg's own checks say this is not the repository it was: swapped, or put back to an older state.
    NotTrusted { detail: String },
    /// Data in the repository is missing or damaged.
    Damaged { detail: String },
    /// The repository was left unfinished by a program that stopped, and borg has to repair its own index first.
    /// The next backup or `borg list` does that; this app does not, because it writes.
    NeedsRecovery,
    /// This archive is not in the repository any more, or not in the index yet.
    NoSuchArchive(ArchiveId),
    /// The path is not in this archive.
    NoSuchPath,
    /// What was asked for is not a regular file.
    NotAFile,
    /// Nothing has been indexed for this location yet.
    NoIndex,
    /// The disk of the repository has no room left.
    Full,
    /// The caller canceled.
    Canceled,
    /// A file on this computer could not be read or written.
    Io(std::io::Error),
    /// The index file is broken. It can be deleted and built again.
    Index(String),
    /// The index was made by a newer version of this app, and is left to it. A program from before an update meets it.
    IndexNewer,
    /// Borg stopped with something this app does not know. `message` is borg's own words and may hold paths: show it,
    /// never log it.
    Borg { code: Option<i32>, message: String },
}

impl Error {
    /// A short name of the cause without any detail, safe to log.
    pub fn code(&self) -> &'static str {
        match self {
            Error::BorgMissing => "borg-missing",
            Error::BorgUnsupported { .. } => "borg-unsupported",
            Error::ModulesUnusable { .. } => "modules-unusable",
            Error::SshNotAllowed => "ssh-not-allowed",
            Error::ServerAway { .. } => "server-away",
            Error::ServerRefused { .. } => "server-refused",
            Error::ServerUnknown { .. } => "server-unknown",
            Error::ServerWithoutBorg { .. } => "server-without-borg",
            Error::ServerBorgTooOld { .. } => "server-borg-too-old",
            Error::ServerFolderNotAllowed { .. } => "server-folder-not-allowed",
            Error::NoPermission { .. } => "no-permission",
            Error::Busy => "busy",
            Error::LockUnseen => "lock-unseen",
            Error::NotThere => "not-there",
            Error::NotARepository { .. } => "not-a-repository",
            Error::PassphraseNeeded => "passphrase-needed",
            Error::PassphraseWrong => "passphrase-wrong",
            Error::PassphraseUnavailable { .. } => "passphrase-unavailable",
            Error::KeyMissing => "key-missing",
            Error::NotTrusted { .. } => "not-trusted",
            Error::Damaged { .. } => "damaged",
            Error::NeedsRecovery => "needs-recovery",
            Error::NoSuchArchive(_) => "no-such-archive",
            Error::NoSuchPath => "no-such-path",
            Error::NotAFile => "not-a-file",
            Error::NoIndex => "no-index",
            Error::Full => "full",
            Error::Canceled => "canceled",
            Error::Io(_) => "io",
            Error::Index(_) => "index",
            Error::IndexNewer => "index-newer",
            Error::Borg { .. } => "borg",
        }
    }
}

/// English text for the command line. The window has its own texts.
impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::BorgMissing => write!(f, "borg is not installed"),
            Error::BorgUnsupported { version } => {
                write!(
                    f,
                    "borg {version} cannot be used; borg 1.2 or 1.4 is needed"
                )
            }
            Error::ModulesUnusable { borg, why } => write!(
                f,
                "borg {borg} cannot be read through its modules: {why}. The plain borg command can do it, but it is slow, \
                 can keep a backup from starting, and removes locks it takes for left over"
            ),
            Error::SshNotAllowed => write!(
                f,
                "these backups are on a server, where reading them can make borg write: it finishes a backup that was \
                 cut off and removes locks it takes for left over"
            ),
            Error::ServerAway { detail } => write!(f, "the server did not answer: {detail}"),
            Error::ServerRefused { detail } => write!(f, "the server refused: {detail}"),
            Error::ServerUnknown { detail } => {
                write!(f, "the server's identity could not be checked: {detail}")
            }
            Error::ServerWithoutBorg { detail } => write!(f, "the server has no borg: {detail}"),
            Error::ServerBorgTooOld { detail } => {
                write!(f, "the borg on the server is too old: {detail}")
            }
            Error::ServerFolderNotAllowed { detail, .. } => {
                write!(f, "the server does not allow this folder: {detail}")
            }
            Error::NoPermission { detail } => write!(f, "no permission: {detail}"),
            Error::Busy => write!(
                f,
                "another program is using the backups, or one that was killed left its lock, which the next backup removes"
            ),
            Error::LockUnseen => write!(
                f,
                "the backups are locked by a program that is not seen here, such as one in a container, or one that crashed"
            ),
            Error::NotThere => write!(f, "there are no backups at this place"),
            Error::NotARepository { detail } => write!(f, "not a borg repository: {detail}"),
            Error::PassphraseNeeded => write!(f, "a passphrase is needed"),
            Error::PassphraseWrong => write!(f, "the passphrase does not open these backups"),
            Error::PassphraseUnavailable { detail } => {
                write!(f, "the passphrase could not be read: {detail}")
            }
            Error::KeyMissing => write!(f, "the key file of these backups is not on this computer"),
            Error::NotTrusted { detail } => {
                write!(f, "these are not the backups they were: {detail}")
            }
            Error::Damaged { detail } => write!(f, "the backups are damaged: {detail}"),
            Error::NeedsRecovery => write!(
                f,
                "a backup was cut off and borg has to finish it first; the next backup does that"
            ),
            Error::NoSuchArchive(_) => write!(f, "this backup is gone or not read yet"),
            Error::NoSuchPath => write!(f, "not in this backup"),
            Error::NotAFile => write!(f, "not a file"),
            Error::NoIndex => write!(f, "nothing has been read from these backups yet"),
            Error::Full => write!(f, "the backup disk is full"),
            Error::Canceled => write!(f, "canceled"),
            Error::Io(e) => write!(f, "{e}"),
            Error::Index(m) => write!(f, "the index cannot be used: {m}"),
            Error::IndexNewer => write!(f, "the index was made by a newer version; update Canopus"),
            Error::Borg { message, .. } => write!(f, "borg stopped: {message}"),
        }
    }
}

impl std::error::Error for Error {}

impl From<std::io::Error> for Error {
    fn from(e: std::io::Error) -> Self {
        Error::Io(e)
    }
}
