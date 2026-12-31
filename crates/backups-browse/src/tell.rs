//! Why a file could not be read, said in a notification: the file manager gets no more than "input/output error".

use std::collections::HashMap;
use std::io::ErrorKind;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use backups_core::{Error, Location};

const TITLE: &str = "Could not open the file";
/// The same reason is not said again for this long, however many files it stops.
const AGAIN: Duration = Duration::from_secs(600);

/// The words for a failure, where there is something a person can do about it.
pub(crate) fn reason(location: &Location, error: &Error) -> Option<&'static str> {
    // Borg's configuration is in every repository: without it the folder is not there.
    let folder = location.local_path().map(std::path::Path::new);
    if folder.is_some_and(|f| !f.join("config").exists()) {
        return Some("The disk is not connected");
    }
    Some(match error {
        Error::Busy => "A backup is running",
        // The window asks whether the plain command may be used.
        Error::ModulesUnusable { .. } => "Open the backups in Canopus",
        Error::ServerAway { .. } => "The server does not answer",
        Error::ServerRefused { .. } => "The server does not let this computer in",
        Error::ServerFolderNotAllowed { .. } => "The server does not allow this folder",
        Error::ServerWithoutBorg { .. } | Error::ServerBorgTooOld { .. } => {
            "The server cannot take backups yet"
        }
        Error::NoPermission { .. } => "No permission to use this folder",
        Error::PassphraseNeeded
        | Error::PassphraseWrong
        | Error::PassphraseUnavailable { .. }
        | Error::KeyMissing => "The saved recovery key does not open these backups",
        Error::Io(e) if e.kind() == ErrorKind::FileTooLarge => {
            "The file is too large to open here. Use Restore in Canopus"
        }
        _ => return None,
    })
}

/// Which reasons were said, and when.
#[derive(Default)]
pub(crate) struct Said(Mutex<HashMap<&'static str, Instant>>);

impl Said {
    /// Whether `reason` is to be said at `now`; it counts as said then.
    pub(crate) fn due(&self, reason: &'static str, now: Instant) -> bool {
        let mut said = self.0.lock().unwrap_or_else(|e| e.into_inner());
        let due = said.get(reason).is_none_or(|at| now - *at >= AGAIN);
        if due {
            said.insert(reason, now);
        }
        due
    }
}

/// Shows a notification on the session's bus. Without one, or without a notification service, only the log has it.
pub fn send(text: &str) {
    let sent = zruntime::block_on(async {
        let builder = zbus::connection::Builder::session();
        let connection = builder
            .method_timeout(Duration::from_secs(2))
            .build()
            .await?;
        backups_plan::notify(&connection, TITLE, text, &[]).await
    });
    if sent.is_err() {
        cosmic_ext_log::warning!("notification-failed", "A notification was not shown");
    }
}
