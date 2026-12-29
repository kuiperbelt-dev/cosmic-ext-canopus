//! Whose lock is on a repository of this computer that borg is about to write to.
//!
//! Borg removes a lock with this computer's name when it sees no process with the lock's number. A backup in a container
//! or a Flatpak has the same name and numbers of its own, so its lock would go while it runs. The writer therefore starts
//! nothing while there is such a lock, unless the lock is surely left over: written before the computer started, or by a
//! borg that the writer itself started. For the latter it notes each borg it starts.

use std::fs;
use std::io;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

const NAME: &str = "started.json";
/// How many seconds the clock of a disk may be coarser than the computer's.
const COARSE: i64 = 2;

/// A borg that the writer started.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Started {
    /// `Location::key` of the repository.
    repository: String,
    process: u32,
    /// In seconds since 1970.
    time: i64,
}

/// The locks of one repository.
#[derive(Clone, Debug)]
pub(crate) struct LeftLocks {
    notes: PathBuf,
    key: String,
    /// `None` for a repository on a server, whose borg looks after the locks there.
    folder: Option<PathBuf>,
    /// `BORG_HOST_ID`, which stands in for the computer's name.
    host: Option<String>,
}

impl LeftLocks {
    pub fn new(data: &Path, key: String, folder: Option<PathBuf>, host: Option<String>) -> Self {
        LeftLocks {
            notes: data.join(NAME),
            key,
            folder,
            host,
        }
    }

    /// Notes a borg that has just started, before it gets to its lock.
    pub fn note(&self, process: u32) -> io::Result<()> {
        if self.folder.is_none() {
            return Ok(());
        }
        let mut all = self.load();
        all.push(Started {
            repository: self.key.clone(),
            process,
            time: now(),
        });
        self.save(&all)
    }

    /// Whether there is a lock with this computer's name whose process is not seen, and which may be in use all the
    /// same. Called while no borg of the writer runs.
    pub fn unseen(&self) -> bool {
        let Some(folder) = &self.folder else {
            return false;
        };
        let locks = locks(&folder.join("lock.exclusive"));
        let all = self.load();
        let kept: Vec<Started> = all
            .iter()
            .filter(|s| s.repository != self.key || locks.iter().any(|l| self.left(s, l)))
            .cloned()
            .collect();
        if kept != all {
            // Notes that stay longer than needed do little harm.
            let _ = self.save(&kept);
        }
        let started = computer_started();
        locks.iter().any(|lock| {
            self.is_here(&lock.host)
                && !alive(lock.process)
                && lock.time >= started
                && !kept.iter().any(|s| self.left(s, lock))
        })
    }

    /// Whether the borg of the note made the lock.
    fn left(&self, note: &Started, lock: &Lock) -> bool {
        note.repository == self.key
            && note.process == lock.process
            && lock.time + COARSE >= note.time
    }

    /// Whether borg takes a lock with this name for one of this computer: `<full name>@<number of the network card>`.
    fn is_here(&self, host: &str) -> bool {
        if let Some(ours) = &self.host {
            return ours == host;
        }
        let first = |name: &str| name.split(['@', '.']).next().unwrap_or("").to_string();
        let ours = fs::read_to_string("/proc/sys/kernel/hostname").unwrap_or_default();
        first(host) == first(ours.trim())
    }

    fn load(&self) -> Vec<Started> {
        fs::read(&self.notes)
            .ok()
            .and_then(|text| serde_json::from_slice(&text).ok())
            .unwrap_or_default()
    }

    /// On the disk when it returns, so that it outlasts a power cut as the lock may.
    fn save(&self, all: &[Started]) -> io::Result<()> {
        let part = self.notes.with_extension("part");
        let file = fs::OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(true)
            .mode(0o600)
            .open(&part)?;
        serde_json::to_writer(&file, all)?;
        file.sync_all()?;
        fs::rename(&part, &self.notes)?;
        match self.notes.parent() {
            Some(folder) => fs::File::open(folder)?.sync_all(),
            None => Ok(()),
        }
    }
}

struct Lock {
    host: String,
    process: u32,
    time: i64,
}

/// What is in `lock.exclusive`: a file named `<host>.<process>-<thread>`. A name of another form is left to borg, which
/// does not touch it.
fn locks(folder: &Path) -> Vec<Lock> {
    let entries = fs::read_dir(folder).into_iter().flatten().flatten();
    entries
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let (host, process) = name.rsplit_once('-')?.0.rsplit_once('.')?;
            Some(Lock {
                host: host.into(),
                process: process.parse().ok()?,
                time: entry.metadata().ok()?.mtime(),
            })
        })
        .collect()
}

fn alive(process: u32) -> bool {
    let Ok(process) = i32::try_from(process) else {
        return false;
    };
    // SAFETY: signal 0 only asks.
    process > 0
        && (unsafe { libc::kill(process, 0) } == 0
            || io::Error::last_os_error().raw_os_error() == Some(libc::EPERM))
}

/// When the computer started, by the clock as it is now. 0 when it cannot be told: no lock is older then.
fn computer_started() -> i64 {
    let text = fs::read_to_string("/proc/stat").unwrap_or_default();
    text.lines()
        .find_map(|l| l.strip_prefix("btime ")?.trim().parse().ok())
        .unwrap_or(0)
}

fn now() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |t| t.as_secs() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// Above the largest process number that Linux gives out.
    const NOBODY: u32 = 99_999_999;

    #[test]
    fn only_a_lock_that_is_surely_left_over_may_go() {
        let temp = tempfile::tempdir().unwrap();
        let folder = temp.path().join("repo");
        let locks = LeftLocks::new(temp.path(), "a".into(), Some(folder.clone()), None);
        let host = fs::read_to_string("/proc/sys/kernel/hostname").unwrap();
        let host = format!("{}.example@1234", host.trim());
        assert!(!locks.unseen(), "no lock");

        let file = |host: &str, process: u32| {
            let _ = fs::remove_dir_all(folder.join("lock.exclusive"));
            fs::create_dir_all(folder.join("lock.exclusive")).unwrap();
            let name = format!("lock.exclusive/{host}.{process}-0");
            fs::File::create(folder.join(name)).unwrap()
        };
        file(&host, std::process::id());
        assert!(!locks.unseen(), "a living one is waited for by borg");
        file("another.example@1234", NOBODY);
        assert!(!locks.unseen(), "borg never removes another computer's");
        let lock = file(&host, NOBODY);
        assert!(locks.unseen());

        // Written before the computer started.
        let boot = UNIX_EPOCH + Duration::from_secs(computer_started() as u64);
        lock.set_modified(boot - Duration::from_secs(1)).unwrap();
        assert!(!locks.unseen());
        lock.set_modified(boot + Duration::from_secs(1)).unwrap();
        assert!(locks.unseen());

        // Noted as our own, but written before that.
        locks.note(NOBODY).unwrap();
        assert!(locks.unseen());
        // A look forgets the notes that no lock is left of.
        lock.set_modified(SystemTime::now()).unwrap();
        assert!(locks.unseen());
        locks.note(NOBODY).unwrap();
        assert!(!locks.unseen());
        assert!(!locks.unseen(), "still noted");
        let other = LeftLocks {
            key: "b".into(),
            ..locks.clone()
        };
        assert!(other.unseen(), "noted for another repository");
    }
}
