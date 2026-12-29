//! The connection to a repository: brings the index up to date, reads contents, extracts.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use crate::command::{self, Plain};
use crate::exec::Exec;
use crate::exec::{HostKey, KeyError, SignIn};
use crate::giving_way::GivingWay;
use crate::index::Index;
use crate::link::{Link, Wait};
use crate::store::{Join, Store};
use crate::update::{self, Source};
use crate::{
    AppDirs, ArchiveId, BackupPath, Error, ExtractProgress, Extracted, Kind, Location,
    NotExtracted, PassphraseSource, Progress, Result, Schedule, Secret, Status, Updated, contents,
};

/// Stops a running call from another thread. The call returns `Error::Canceled` within about a second,
/// or three when a server does not answer.
#[derive(Clone, Debug, Default)]
pub struct Cancel(Arc<AtomicBool>);

impl Cancel {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn cancel(&self) {
        self.0.store(true, Ordering::Relaxed);
    }

    pub fn is_canceled(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }
}

/// How the repository is being read.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Reader {
    /// Through borg's own modules, which is quick.
    Modules { borg: String },
    /// Through the plain `borg` command, which the caller allowed because of `why`. Everything works, only slower, and names that are not UTF-8
    /// show question marks.
    Command { borg: String, why: String },
}

/// Talks to one repository. Starts nothing until the first call that needs it. Can be shared between threads: contents
/// can be read while an update is running.
///
/// Over SSH everything goes through one connection, which ends with the session.
///
/// Only ever takes borg's shared lock, for about half a second at a time, so that a backup another program starts can get
/// in. While another program has the repository, calls wait for as long as that takes.
pub struct Session {
    pub(crate) dirs: AppDirs,
    pub(crate) location: Location,
    pub(crate) link: Link,
    plain: Plain,
    /// Which archives go on another series.
    join: Option<Join>,
    /// Set once the plain command is allowed.
    command: OnceLock<Reader>,
    patience: Option<Duration>,
}

impl Session {
    pub fn new(dirs: AppDirs, location: Location, secrets: Arc<dyn PassphraseSource>) -> Session {
        Session::with_env(dirs, location, secrets, Vec::new())
    }

    /// Puts our archives, whose names start as `ours` says, into the series `before`, a host and label, so that the
    /// timeline goes on where another program's backups ended.
    pub fn continue_series(&mut self, ours: &str, before: (&str, &str)) {
        self.join = Some(Join {
            ours: ours.to_string(),
            host: before.0.to_string(),
            label: before.1.to_string(),
        });
    }

    /// Like `new`, with variables on top of the environment for borg. For tests: HOME and `BORG_BASE_DIR` below a
    /// temporary folder keep borg away from the user's own.
    pub fn with_env(
        dirs: AppDirs,
        location: Location,
        secrets: Arc<dyn PassphraseSource>,
        env: Vec<(OsString, OsString)>,
    ) -> Session {
        let exec = Exec::new(location.clone(), dirs.clone(), env);
        let folder = location.local_path().map(PathBuf::from);
        let giving = Arc::new(GivingWay::new(folder));
        Session {
            dirs,
            location,
            link: Link::new(exec.clone(), secrets.clone(), giving.clone()),
            plain: Plain {
                exec,
                secrets,
                giving,
            },
            join: None,
            command: OnceLock::new(),
            patience: None,
        }
    }

    /// Makes `check` and `read_file` give up with `Error::Busy` after this long, for callers that nobody can cancel.
    pub fn set_patience(&mut self, patience: Duration) {
        self.patience = Some(patience);
    }

    /// When the other program makes its backups, as far as it is known.
    pub fn expect(&self, schedule: Schedule) {
        self.link.giving.expect(schedule);
    }

    /// Call before the computer sleeps, so that no lock stays behind on a server. No call opens the repository from now
    /// on, each waits and can be canceled. A request under way ends, the lock is let go, and the connection to a server
    /// is ended. Returns when the repository is free, after `within` at most. A call that reads through the plain `borg`
    /// command is not stopped, and loses its connection to a server.
    pub fn suspend(&self, within: Duration) {
        self.link.suspend(within);
    }

    /// The calls go on by themselves. The time asleep does not count toward giving up on a server.
    pub fn resume(&self) {
        self.link.resume();
    }

    /// Whether and why reading waits, and the numbers of the last reading.
    pub fn status(&self) -> Status {
        self.link.giving.status()
    }

    /// How long a server that was there may be away before a call gives up. For tests.
    #[doc(hidden)]
    pub fn set_away_limit(&self, limit: Duration) {
        self.link.set_away_limit(limit);
    }

    /// Allows opening a repository that is reached over SSH (`Location::is_remote`). Without it every call that would do so
    /// is `Error::SshNotAllowed`. There the server's own borg opens the repository, and it can write while it does: when a
    /// backup was cut off, it first repairs the repository's index, and it removes locks whose process it does not see.
    /// This app cannot keep it from that. In a folder none of this applies.
    pub fn allow_ssh(&self) {
        self.plain.exec.allow_ssh();
    }

    /// The key of a server that is not known yet, to be shown before `trust`. `None` when there is none to offer.
    /// Needs `allow_ssh`, as the three do.
    pub fn server_key(&self) -> Option<HostKey> {
        self.plain.exec.offered_key()
    }

    /// Adds `key` to the known hosts, once the user says it is their server.
    pub fn trust(&self, key: &HostKey) -> std::io::Result<()> {
        self.plain.exec.trust(key)
    }

    /// This computer's public key, to be added on the server.
    pub fn public_key(&self) -> std::io::Result<String> {
        self.plain.exec.public_key()
    }

    /// Whether the server lets this computer in without a password, with the keys and the agent there are.
    /// `Error::ServerRefused` when it does not, `Error::ServerUnknown` for a server whose key is not known yet.
    /// Needs `allow_ssh`. Opens no repository: `check` does, and tells a server without borg.
    pub fn sign_in(&self) -> Result<SignIn> {
        self.plain.exec.sign_in()
    }

    /// Makes a key of the app's own for this place, unless there is one, and adds it to the server's
    /// `authorized_keys`, signing in once with `password`. The key may only serve borg for `folder` and below, named
    /// as the server does. Answers with the private key, to be saved as `Location::ssh_key`. Only after the user
    /// said yes. Needs `allow_ssh`.
    pub fn install_key(
        &self,
        password: &Secret,
        folder: &str,
        cancel: &Cancel,
    ) -> std::result::Result<PathBuf, KeyError> {
        self.plain.exec.install_key(password, folder, cancel)
    }

    /// Allows the plain `borg` command, and uses it from now on. Nothing else in this app turns to it: see
    /// `Error::ModulesUnusable` for what it means. Call it before the session is used.
    pub fn use_command(&self, why: &str) -> Result<()> {
        let borg = command::version(&self.plain.exec)?;
        let _ = self.command.set(Reader::Command {
            borg,
            why: why.to_string(),
        });
        Ok(())
    }

    /// Whether the plain command is in use, from whichever call was first to need it.
    pub fn uses_command(&self) -> bool {
        self.command.get().is_some()
    }

    fn reader(&self, cancel: &Cancel) -> Result<Reader> {
        match self.command.get() {
            Some(command) => Ok(command.clone()),
            None => Ok(Reader::Modules {
                borg: self.link.start(cancel)?,
            }),
        }
    }

    /// Opens the repository, checks the passphrase, and says which reader is used. For "does this work?" in the import.
    /// Waits while a backup is running. `Error::ModulesUnusable` when only the plain command could read it.
    pub fn check(&self, cancel: &Cancel) -> Result<Reader> {
        let wait = self.patient(cancel);
        let reader = self.reader(cancel)?;
        match reader {
            Reader::Modules { .. } => self.link.check(&wait)?,
            Reader::Command { .. } => drop(self.plain.archives(&wait)?),
        }
        Ok(reader)
    }

    /// Brings the index up to date: drops archives that are gone, then reads the ones it does not have, newest first,
    /// `limit` at most. Each is saved when it is done, so stopping loses at most one. Waits while another program holds
    /// the repository. Call it again whenever there may be new archives; without any it takes one short look.
    ///
    /// Only one update runs at a time, over all processes; a second one waits for the first.
    ///
    /// Give it a thread of its own: from the second archive on, that thread has the lowest priority.
    pub fn update(
        &self,
        limit: Option<usize>,
        cancel: &Cancel,
        progress: &mut dyn FnMut(Progress),
    ) -> Result<Updated> {
        let source = match self.reader(cancel)? {
            Reader::Modules { .. } => Source::Modules(&self.link),
            Reader::Command { .. } => Source::Command(&self.plain),
        };
        let mut store = loop {
            if cancel.is_canceled() {
                return Err(Error::Canceled);
            }
            match Store::open(&self.dirs, &self.location)? {
                Some(store) => break store,
                None => std::thread::sleep(Duration::from_millis(200)),
            }
        };
        store.join(self.join.clone())?;
        self.link.giving.start_update();
        let done = update::update(&source, &self.link.giving, store, limit, cancel, progress);
        // The last hold is told only when asked for.
        self.link.longest_hold();
        self.link.giving.end_update();
        done
    }

    /// Writes the contents of one file, or its first `limit` bytes. `Error::NoSuchArchive` when the archive was deleted
    /// since the last update; the index knows then too. Returns how many bytes were written. Waits while another program
    /// holds the repository.
    pub fn read_file(
        &self,
        archive: ArchiveId,
        path: &BackupPath,
        limit: Option<u64>,
        out: &mut dyn Write,
        cancel: &Cancel,
    ) -> Result<u64> {
        let index = Index::open(&self.dirs, &self.location)?;
        let (_, file) = index.stored_at(index.at(archive)?, path)?;
        if file.entry.kind != Kind::File {
            return Err(Error::NotAFile);
        }
        let limit = limit.unwrap_or(u64::MAX);
        let wait = self.patient(cancel);
        match self.reader(cancel)? {
            Reader::Modules { .. } => {
                contents::read_file(&self.link, archive, &file, limit, out, &wait)
                    .map_err(|e| self.gone_or(e, archive, &wait))
            }
            Reader::Command { .. } => {
                // Of a file with several names, borg prints the contents only for the one it stored first.
                let first = match file.link {
                    Some(id) => &index.path_of(id, &mut HashMap::new())?,
                    None => path,
                };
                self.plain
                    .read_file(&index.archive(archive)?.name, first, limit, out, &wait)
                    .map_err(|e| named(e, archive))
            }
        }
    }

    /// Extracts files and folders (with everything in them) into `staging`, which must exist and be empty. The full
    /// backup path is kept below it: `home/ada/x` ends up as `<staging>/home/ada/x`. Permissions, times, links, access
    /// lists and extended attributes are restored; the owner only when run as root. Never writes outside `staging`.
    ///
    /// `Error::NoSuchArchive` when something could not be read because the archive was deleted meanwhile; what is in
    /// `staging` then is not all of it. The index knows then too.
    ///
    /// Folders above the ones asked for are made with permissions for the user only. Waits while another program holds
    /// the repository.
    pub fn extract(
        &self,
        archive: ArchiveId,
        paths: &[BackupPath],
        staging: &Path,
        cancel: &Cancel,
        progress: &mut dyn FnMut(ExtractProgress),
    ) -> Result<Extracted> {
        if std::fs::read_dir(staging)?.next().is_some() {
            return Err(Error::Io(std::io::Error::new(
                std::io::ErrorKind::DirectoryNotEmpty,
                "the staging folder is not empty",
            )));
        }
        let staging = std::path::absolute(staging)?;
        let index = Index::open(&self.dirs, &self.location)?;
        let progress: RefCell<&mut dyn FnMut(ExtractProgress)> = RefCell::new(progress);
        let notice = |since| (progress.borrow_mut())(ExtractProgress::WaitingForLock { since });
        let wait = Wait {
            cancel,
            at_most: None,
            notice: &notice,
            long: false,
        };
        match self.reader(cancel)? {
            Reader::Modules { .. } => {
                let done = contents::extract(
                    &self.link, &index, archive, paths, &staging, &wait, &progress,
                )
                .map_err(|e| self.gone_or(e, archive, &wait))?;
                if !done.failed.is_empty() && self.forget_if_gone(archive, &wait) {
                    return Err(Error::NoSuchArchive(archive));
                }
                Ok(done)
            }
            Reader::Command { .. } => self
                .extract_plain(&index, archive, paths, &staging, &wait, &progress)
                .map_err(|e| named(e, archive)),
        }
    }

    /// `e`, or that the archive was deleted when that is why its data is not there.
    fn gone_or(&self, e: Error, archive: ArchiveId, wait: &Wait) -> Error {
        if matches!(e, Error::Damaged { .. }) && self.forget_if_gone(archive, wait) {
            return Error::NoSuchArchive(archive);
        }
        e
    }

    /// Whether the archive is not in the repository any more. Then the list in the index is brought up to date, unless
    /// an update is running, which does that itself.
    fn forget_if_gone(&self, archive: ArchiveId, wait: &Wait) -> bool {
        let gone = self.link.is_gone(archive, wait).unwrap_or(false);
        if gone
            && let Ok(Some(mut store)) = Store::open(&self.dirs, &self.location)
            && store.join(self.join.clone()).is_ok()
        {
            let giving = &self.link.giving;
            let _ = update::refresh(&Source::Modules(&self.link), giving, &mut store, wait);
        }
        gone
    }

    fn extract_plain(
        &self,
        index: &Index,
        archive: ArchiveId,
        paths: &[BackupPath],
        staging: &Path,
        wait: &Wait,
        progress: &RefCell<&mut dyn FnMut(ExtractProgress)>,
    ) -> Result<Extracted> {
        let mut out = Extracted::default();
        let mut there = Vec::new();
        let (mut files, mut bytes) = (0, 0);
        for path in paths {
            match index.entry(archive, path) {
                Ok(e) => {
                    let folder = e.kind == Kind::Folder;
                    files += if folder { e.files } else { 1 };
                    bytes += e.size;
                    there.push(path.clone());
                }
                Err(Error::NoSuchPath) => out.missing.push(path.clone()),
                Err(e) => return Err(e),
            }
        }
        let report = |done: u64, now: u64| {
            (progress.borrow_mut())(ExtractProgress::Files {
                done,
                total: files,
                bytes: now,
                total_bytes: bytes,
            });
        };
        report(0, 0);
        if !there.is_empty() {
            let name = index.archive(archive)?.name;
            for warning in self.plain.extract(&name, &there, staging, wait)? {
                // Borg writes `path: reason`.
                let (path, why) = warning.rsplit_once(": ").unwrap_or(("", &warning));
                let path = BackupPath::new(path);
                out.failed.push(NotExtracted {
                    left: contents::is_there(staging, &path),
                    path,
                    why: why.to_string(),
                });
            }
            let lost = contents::lost_without_a_word(index, archive, &there, staging, wait.cancel)?;
            for path in lost {
                if !out.failed.iter().any(|f| f.path == path) {
                    out.failed.push(NotExtracted {
                        left: contents::is_there(staging, &path),
                        path,
                        why: "not there after extracting, or not the only one of this name".into(),
                    });
                }
            }
        }
        (out.files, out.bytes) = (files.saturating_sub(out.failed.len() as u64), bytes);
        report(out.files, out.bytes);
        Ok(out)
    }

    /// How the calls that a user waits for do so.
    pub(crate) fn patient<'a>(&self, cancel: &'a Cancel) -> Wait<'a> {
        Wait {
            cancel,
            at_most: self.patience,
            notice: &|_| {},
            long: false,
        }
    }

    /// The process that reads, while there is one. For tests, which kill it.
    #[doc(hidden)]
    pub fn helper_id(&self) -> Option<u32> {
        self.link.helper_id()
    }

    /// The longest time this session held borg's lock in one go. Not counted for the plain command.
    pub fn longest_hold(&self) -> Duration {
        self.link.longest_hold()
    }
}

/// The `borg` command says that there is no such archive, without its id.
fn named(e: Error, archive: ArchiveId) -> Error {
    match e {
        Error::NoSuchArchive(_) => Error::NoSuchArchive(archive),
        e => e,
    }
}
