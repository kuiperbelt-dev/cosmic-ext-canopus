//! Reads borg repositories, keeps an index of what every archive holds, and answers questions about it.
//!
//! Nothing here writes to a repository. [`exec`] is the only module that starts a program, and it can only start
//! the reading ones.
//!
//! Two types do the work:
//!
//! - [`Index`] answers from the local database. It is quick, needs no server, no passphrase and no borg, and can be
//!   open many times at once, also while a [`Session`] is adding archives.
//! - [`Session`] talks to the repository: it brings the index up to date, reads file contents and extracts. Its calls
//!   block, so call them from a thread of their own.

mod adding;
mod between;
mod changes;
mod command;
mod contents;
mod due;
mod error;
pub mod exec;
mod giving_way;
mod index;
mod left_locks;
mod line;
mod link;
mod live;
mod location;
mod lock;
mod pace;
mod pack;
mod path;
mod pieces;
mod pipe;
pub mod say;
mod search;
mod secret;
mod session;
mod store;
mod types;
mod update;
mod write;

pub use between::{Between, Changed, FileChange, MOST_FILES, Since, What};
pub use due::Schedule;
pub use error::{Error, Result};
pub use exec::{HostKey, KeyError, SignIn};
pub use giving_way::{Status, Tally, Waiting};
pub use index::Index;
pub use live::{Difference, LiveRoot};
pub use location::{AppDirs, Location};
pub use lock::RunLock;
pub use pack::Attributes;
pub use path::BackupPath;
pub use pieces::{Contents, Piece, PieceId, SmallFile};
pub use secret::{Fixed, FromFd, NoPassphrase, PassphraseSource, Secret};
pub use session::{Cancel, Reader, Session};
pub use types::*;
#[allow(clippy::disallowed_types)]
pub use write::{Always, Doomed, NewArchive, Stop, Write, WriteEvent, Writer, Wrote};

/// UTC time of day with milliseconds, for log lines. Logs hold counts, timings and error codes, never file names.
pub fn clock() -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    let s = now.as_secs() % 86_400;
    format!(
        "{:02}:{:02}:{:02}.{:03}",
        s / 3600,
        s / 60 % 60,
        s % 60,
        now.subsec_millis()
    )
}
