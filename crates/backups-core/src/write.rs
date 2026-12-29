//! Writing to a repository: what can be asked for, and the types that go with it. Only the runner writes.

#![allow(clippy::disallowed_types)]

use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{BufRead, BufReader, Read};
use std::path::PathBuf;
use std::process::{Command, ExitStatus};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::time::{Duration, Instant};

use zeroize::Zeroizing;

use crate::command::{cause, last_words, listed, writing_version};
use crate::exec::{Exec, Run};
use crate::left_locks::LeftLocks;
use crate::{
    AppDirs, ArchiveInfo, BackupPath, Error, Location, PassphraseSource, RepositoryId, Result,
    RunLock, Secret,
};

/// Every way of writing. There is no way to pass a subcommand or an option as text.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Write {
    /// `borg init --encryption repokey-blake2`
    Init,
    /// Sets the room kept free on a local disk, or gives it up.
    Reserve(bool),
    /// `borg key export`, to standard output.
    ExportKey,
    Create(NewArchive),
    Delete(Doomed),
    Compact,
    /// `borg check --repository-only`, a part of it.
    CheckPart,
    /// `borg check --archives-only --last 1`
    CheckNewest,
}

/// What `borg create` is given.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NewArchive {
    pub name: String,
    /// Absolute folders and files.
    pub roots: Vec<PathBuf>,
    /// Files that no rule leaves out.
    pub always: Vec<Always>,
    /// Lines for `--exclude-from`.
    pub rules: Vec<Vec<u8>>,
    /// Folders holding a file of one of these names are left out, besides the ones that always are.
    pub if_present: Vec<String>,
    /// Whether folders tagged as caches are left out (`--exclude-caches`).
    pub exclude_caches: bool,
    /// As `--compression` takes it, such as `zstd,3`.
    pub compression: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Always {
    /// Absolute.
    pub file: PathBuf,
    /// Whether borg is given its path: it does not come to it from one of the `roots`.
    pub named: bool,
}

/// Archives to remove, by name. Never empty: `borg delete` without a name means the whole repository.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Doomed {
    first: String,
    rest: Vec<String>,
}

impl Doomed {
    /// The names of those in `archives` that `chosen` takes. `None` when it takes none.
    pub fn pick(archives: &[ArchiveInfo], chosen: &dyn Fn(&ArchiveInfo) -> bool) -> Option<Doomed> {
        let mut names = archives
            .iter()
            .filter(|a| chosen(a))
            .map(|a| a.name.clone());
        let first = names.next()?;
        Some(Doomed {
            first,
            rest: names.collect(),
        })
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(&self.first)
            .chain(&self.rest)
            .map(String::as_str)
    }
}

/// Ends a run from another thread. Borg gets SIGINT, so that it keeps a checkpoint, and SIGTERM when it does not end
/// within the patience asked for.
#[derive(Clone, Debug, Default)]
pub struct Stop(Arc<AtomicU64>);

impl Stop {
    pub fn new() -> Stop {
        Stop::default()
    }

    /// Asks to end. The shortest patience asked for holds. Only an atomic is touched, so a signal handler may call it.
    pub fn stop(&self, patience: Duration) {
        // Zero is "not asked".
        let ms = (patience.as_millis() as u64).saturating_add(1);
        let _ = self
            .0
            .fetch_update(Ordering::SeqCst, Ordering::SeqCst, |old| {
                Some(if old == 0 { ms } else { old.min(ms) })
            });
    }

    /// The patience, once an end was asked for.
    pub fn asked(&self) -> Option<Duration> {
        match self.0.load(Ordering::SeqCst) {
            0 => None,
            ms => Some(Duration::from_millis(ms - 1)),
        }
    }
}

/// What happens while borg writes.
#[derive(Clone, Debug)]
pub enum WriteEvent {
    /// `files` and `bytes` read so far, and of those the bytes the repository did not have.
    Progress {
        files: u64,
        bytes: u64,
        new_bytes: u64,
        /// The file borg is at, when it says so.
        at: Option<BackupPath>,
    },
    /// A file that could not be read and is left out.
    Unread(BackupPath),
    /// A message of borg's. May hold paths: never log it.
    Log(String),
}

/// How a write ended well. A failure is an `Error`; one that was asked to stop is `Error::Canceled`.
#[derive(Debug)]
pub enum Wrote {
    Done,
    /// Done, and borg warned: files were left out, or a name to remove was not there.
    Warned,
    /// The exported key.
    Key(Secret),
}

/// Writes to one repository, while the run's lock is held.
pub struct Writer {
    exec: Exec,
    secrets: Arc<dyn PassphraseSource>,
    locks: LeftLocks,
    patience: Duration,
    _lock: RunLock,
}

/// How long borg has after SIGTERM before it and everything it started is killed.
const LAST: Duration = Duration::from_secs(10);
/// How much of borg's messages is kept, in bytes.
const KEEP: usize = 16 * 1024;
/// How long another program that has the repository is waited for.
const PATIENCE: Duration = Duration::from_secs(600);
/// How long to wait before the repository is looked at again.
const PAUSE: Duration = Duration::from_secs(1);
/// Borg's exit code for a repository that stays locked.
const LOCKED: i32 = 73;

impl Writer {
    pub fn new(
        dirs: AppDirs,
        location: Location,
        secrets: Arc<dyn PassphraseSource>,
        lock: RunLock,
    ) -> Writer {
        Writer::with_env(dirs, location, secrets, lock, Vec::new())
    }

    /// Like `new`, with variables on top of the environment for borg. For tests: HOME and `BORG_BASE_DIR` below a
    /// temporary folder keep borg away from the user's own.
    pub fn with_env(
        dirs: AppDirs,
        location: Location,
        secrets: Arc<dyn PassphraseSource>,
        lock: RunLock,
        env: Vec<(OsString, OsString)>,
    ) -> Writer {
        let mut exec = Exec::new(location, dirs, env);
        exec.for_writing(false);
        // The user chose to back up to this address.
        exec.allow_ssh();
        let locks = LeftLocks::new(
            &exec.dirs.data,
            exec.location.key(),
            exec.location.local_path().map(PathBuf::from),
            exec.var("BORG_HOST_ID")
                .filter(|id| !id.is_empty())
                .map(|id| id.to_string_lossy().into_owned()),
        );
        Writer {
            exec,
            secrets,
            locks,
            patience: PATIENCE,
            _lock: lock,
        }
    }

    /// How long another program that has the repository is waited for, in place of ten minutes.
    pub fn set_patience(&mut self, patience: Duration) {
        self.patience = patience;
    }

    /// `Error::BorgUnsupported` unless the installed borg is one that can make backups.
    pub fn check_version(&self) -> Result<()> {
        writing_version(&self.exec).map(drop)
    }

    /// For a repository that was imported without encryption. Borg otherwise refuses one it does not know.
    pub fn allow_unencrypted(&mut self) {
        self.exec.for_writing(true);
    }

    /// Runs one write. A stop that reached borg ends in `Error::Canceled`, however borg ended.
    pub fn run(
        &mut self,
        write: &Write,
        stop: &Stop,
        events: &mut dyn FnMut(WriteEvent),
    ) -> Result<Wrote> {
        let secret = self.secrets.passphrase(&self.exec.location)?;
        // Without one, borg would make a repository that an empty passphrase opens.
        if *write == Write::Init && secret.as_ref().is_none_or(|s| s.expose().is_empty()) {
            return Err(Error::PassphraseNeeded);
        }
        let mut done = self.past_others(stop, &mut || {
            let command = self.exec.write_command(write, secret.as_ref())?;
            self.borg(command, stop, &mut *events)
        })?;
        let check = matches!(write, Write::CheckPart | Write::CheckNewest);
        // Progress comes a few times a second, so the last one can lack much of the run: all of it, when the files were
        // unchanged and quick to go through. What borg says of the finished archive is exact.
        if matches!(write, Write::Create(_))
            && let Some(made) = made(&done.out)
        {
            events(made);
        }
        match done.status.code() {
            Some(0) if *write == Write::ExportKey => {
                Ok(Wrote::Key(Secret::new(std::mem::take(&mut *done.out))))
            }
            Some(0) => Ok(Wrote::Done),
            // From `check`, a warning says that something is damaged.
            Some(1) if check => Err(Error::Damaged {
                detail: done.last(),
            }),
            Some(1 | 100..=127) => Ok(Wrote::Warned),
            _ if done.disk_full => Err(Error::Full),
            code => Err(
                match self.exec.settle(cause(
                    code,
                    done.messages(),
                    self.exec.location.remote_borg.as_deref(),
                )) {
                    Error::Borg { message, .. } if check && code.is_some() => {
                        Error::Damaged { detail: message }
                    }
                    e => e,
                },
            ),
        }
    }

    /// The repository's id. `None` when there is no repository at the place: nothing there, or an empty folder.
    pub fn id(&mut self, stop: &Stop) -> Result<Option<RepositoryId>> {
        match self.list(stop) {
            Ok((id, _)) => Ok(Some(RepositoryId(id))),
            Err(Error::NotThere) => Ok(None),
            Err(Error::NotARepository { .. }) if empty_folder(&self.exec.location) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Everything in the repository, checkpoints included.
    pub fn archives(&mut self, stop: &Stop) -> Result<Vec<ArchiveInfo>> {
        Ok(self.list(stop)?.1)
    }

    /// The repository's id as its folder on this computer says, without borg and without its passphrase.
    pub fn id_in_folder(&self) -> Option<RepositoryId> {
        let config = std::fs::read_to_string(self.exec.location.local_path()?.join("config"));
        config.ok()?.lines().find_map(|line| {
            let (name, value) = line.split_once('=')?;
            (name.trim() == "id").then(|| RepositoryId(value.trim().into()))
        })
    }

    fn list(&mut self, stop: &Stop) -> Result<(String, Vec<ArchiveInfo>)> {
        let secret = self.secrets.passphrase(&self.exec.location)?;
        let done = self.past_others(stop, &mut || {
            let command = self.exec.command(&Run::ListArchives, secret.as_ref())?;
            self.borg(command, stop, &mut |_| {})
        })?;
        match done.status.code() {
            Some(0 | 1) => {
                let (id, archives) = listed(&done.out)?;
                let archives = archives
                    .into_iter()
                    .map(|(a, host, user)| ArchiveInfo {
                        id: a.id,
                        name: a.name,
                        host,
                        user,
                        time: a.time,
                        end: a.end,
                    })
                    .collect();
                Ok((id, archives))
            }
            code => Err(self.exec.settle(cause(
                code,
                done.messages(),
                self.exec.location.remote_borg.as_deref(),
            ))),
        }
    }

    /// Runs `borg` once no other program has the repository, for as long as the patience lasts.
    fn past_others(&self, stop: &Stop, borg: &mut dyn FnMut() -> Result<Done>) -> Result<Done> {
        let start = Instant::now();
        loop {
            let unseen = self.locks.unseen();
            if !unseen {
                let done = borg()?;
                if done.status.code() != Some(LOCKED) {
                    return Ok(done);
                }
            }
            let end = Instant::now() + PAUSE;
            if end.duration_since(start) >= self.patience {
                return Err(if unseen {
                    Error::LockUnseen
                } else {
                    Error::Busy
                });
            }
            while Instant::now() < end {
                if stop.asked().is_some() {
                    return Err(Error::Canceled);
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        }
    }

    /// Runs borg to its end, telling what it says on the way.
    fn borg(
        &self,
        command: Command,
        stop: &Stop,
        events: &mut dyn FnMut(WriteEvent),
    ) -> Result<Done> {
        if stop.asked().is_some() {
            return Err(Error::Canceled);
        }
        let mut child = self.exec.start(command)?;
        // Without the note a lock that this borg leaves when it is killed stays until the computer is started again.
        let _ = self.locks.note(child.id());
        let mut out = child.stdout.take().expect("asked for in exec");
        let err = child.stderr.take().expect("asked for in exec");
        let out = std::thread::spawn(move || {
            let mut all = Zeroizing::new(Vec::new());
            let _ = out.read_to_end(&mut all);
            all
        });
        let (send, lines) = mpsc::channel();
        std::thread::spawn(move || {
            let mut err = BufReader::new(err);
            loop {
                let mut line = Vec::new();
                match err.read_until(b'\n', &mut line) {
                    Ok(0) | Err(_) => break,
                    Ok(_) if send.send(line).is_err() => break,
                    Ok(_) => {}
                }
            }
        });
        let mut said = Said::default();
        let id = child.id() as i32;
        let mut asked = Asked::No;
        let mut ended = None;
        let status = loop {
            match lines.recv_timeout(Duration::from_millis(50)) {
                Ok(line) => said.line(&line, events),
                Err(RecvTimeoutError::Timeout) => {}
                // Borg closed its messages, and ends in a moment.
                Err(RecvTimeoutError::Disconnected) => {
                    std::thread::sleep(Duration::from_millis(10))
                }
            }
            if let Some(status) = child.try_wait()? {
                // What SSH keeps running may hold the pipe open, so this does not wait for its end.
                let until = *ended.get_or_insert_with(Instant::now) + Duration::from_secs(1);
                while let Some(left) = until.checked_duration_since(Instant::now()) {
                    let Ok(line) = lines.recv_timeout(left.min(Duration::from_millis(100))) else {
                        break;
                    };
                    said.line(&line, events);
                }
                break status;
            }
            let Some(patience) = stop.asked() else {
                continue;
            };
            // SAFETY: the child has not been waited for, so the id is still its own; its session is a group with the
            // same number.
            let kill = |to: i32, signal| unsafe { libc::kill(to, signal) };
            asked = match asked {
                // Borg saves a checkpoint and ends.
                Asked::No => {
                    kill(id, libc::SIGINT);
                    Asked::Interrupt(Instant::now())
                }
                Asked::Interrupt(at) if at.elapsed() >= patience => {
                    kill(id, libc::SIGTERM);
                    Asked::Terminate(Instant::now())
                }
                Asked::Terminate(at) if at.elapsed() >= LAST => {
                    kill(-id, libc::SIGKILL);
                    Asked::Terminate(Instant::now())
                }
                same => same,
            };
        };
        if !matches!(asked, Asked::No) {
            return Err(Error::Canceled);
        }
        Ok(Done {
            status,
            out: out.join().unwrap_or_default(),
            text: said.text,
            disk_full: said.disk_full,
        })
    }
}

/// How far ending a run has gone.
#[derive(Clone, Copy)]
enum Asked {
    No,
    Interrupt(Instant),
    Terminate(Instant),
}

/// How a borg ended.
struct Done {
    status: ExitStatus,
    out: Zeroizing<Vec<u8>>,
    text: VecDeque<String>,
    disk_full: bool,
}

impl Done {
    fn messages(&self) -> String {
        self.text.iter().map(|l| format!("{l}\n")).collect()
    }

    fn last(&self) -> String {
        last_words(&self.messages())
    }
}

/// What borg wrote to its messages.
#[derive(Default)]
struct Said {
    text: VecDeque<String>,
    bytes: usize,
    /// A write failed for lack of room.
    disk_full: bool,
}

impl Said {
    /// One line: a JSON object of `--log-json`, or plain text, as from SSH.
    fn line(&mut self, line: &[u8], events: &mut dyn FnMut(WriteEvent)) {
        let json = serde_json::from_slice::<serde_json::Value>(line).ok();
        let Some(json) = json.filter(|j| j["type"].is_string()) else {
            let text = String::from_utf8_lossy(line).trim_end().to_string();
            self.message(text, events);
            return;
        };
        let count = |name: &str| json[name].as_u64().unwrap_or(0);
        match json["type"].as_str() {
            Some("archive_progress") if json["finished"] != true => events(WriteEvent::Progress {
                files: count("nfiles"),
                bytes: count("original_size"),
                new_bytes: count("deduplicated_size"),
                at: json["path"]
                    .as_str()
                    .filter(|p| !p.is_empty())
                    .map(BackupPath::new),
            }),
            // A file borg could not read.
            Some("file_status") if json["status"] == "E" => {
                if let Some(path) = json["path"].as_str() {
                    events(WriteEvent::Unread(BackupPath::new(path)));
                }
            }
            Some("log_message") => {
                let text = json["message"].as_str().unwrap_or_default().to_string();
                self.message(text, events);
            }
            _ => {}
        }
    }

    fn message(&mut self, text: String, events: &mut dyn FnMut(WriteEvent)) {
        if text.trim().is_empty() {
            return;
        }
        // The second is from a server's borg, which finds too little room before it writes.
        self.disk_full |= text.contains("No space left on device")
            || text.contains("Insufficient free space to complete transaction");
        events(WriteEvent::Log(text.clone()));
        self.bytes += text.len();
        self.text.push_back(text);
        while self.bytes > KEEP && self.text.len() > 1 {
            self.bytes -= self.text.pop_front().map_or(0, |l| l.len());
        }
    }
}

/// The counts of the finished archive, from what `borg create --json` printed.
fn made(out: &[u8]) -> Option<WriteEvent> {
    let out: serde_json::Value = serde_json::from_slice(out).ok()?;
    let count = |name: &str| out["archive"]["stats"][name].as_u64();
    Some(WriteEvent::Progress {
        files: count("nfiles")?,
        bytes: count("original_size")?,
        new_bytes: count("deduplicated_size")?,
        at: None,
    })
}

/// Whether the address is a folder of this computer with nothing in it.
fn empty_folder(location: &Location) -> bool {
    location
        .local_path()
        .and_then(|folder| std::fs::read_dir(folder).ok())
        .is_some_and(|mut all| all.next().is_none())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ArchiveId, Time};

    /// `borg delete` without a name means the whole repository, so there is no removal of nothing.
    #[test]
    fn an_empty_removal_starts_nothing() {
        let one = ArchiveInfo {
            id: ArchiveId([0; 32]),
            name: "tern-2027".into(),
            host: String::new(),
            user: String::new(),
            time: Time(0),
            end: None,
        };
        assert_eq!(Doomed::pick(&[], &|_| true), None);
        assert_eq!(Doomed::pick(&[one], &|_| false), None);
    }

    /// A server says this when its disk has too little room, with an exit code that says nothing.
    #[test]
    fn a_server_without_room_is_a_full_disk() {
        let mut said = Said::default();
        let line = br#"{"type": "log_message", "message": "Insufficient free space to complete transaction (required: 546.58 MB, available: 204.81 MB)."}"#;
        said.line(line, &mut |_| {});
        assert!(said.disk_full);
    }
}
