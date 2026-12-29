//! Keeping out of the way of the program that makes the backups: the pace of holds, waiting while it works, pausing when
//! its next backup is due, and noticing when that one does not appear. What the window says about it is a [`Status`].

use std::collections::hash_map::DefaultHasher;
use std::fs;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::Time;
use crate::due::{self, Newest, Rhythm, Schedule};
use crate::pace::Pace;

/// How long the lock of another program is waited for before that is worth saying: a listing is over sooner.
const WORTH_SAYING: Duration = Duration::from_millis(1500);
/// After this long without any change in the repository, its lock is taken for one that was left behind. A backup of
/// files that did not change can be quiet for a long time, until its next checkpoint.
const LEFT_BEHIND: Duration = Duration::from_secs(35 * 60);
/// Pauses between two tries for a lock that another program has, growing from the first to the last.
const TRIES: [u64; 4] = [700, 1500, 3000, 5000];

/// Why nothing is being read right now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waiting {
    /// Another program has the repository.
    Backup,
    /// Nothing in the repository has changed for a long time: a program that was killed seems to have left its lock.
    LeftLock,
    /// Another backup is due, and reading makes room for it.
    Due,
}

/// Counts and durations of the reading, for the log and the window. No names.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Tally {
    /// How long the last update took, or has taken so far.
    pub reading: Duration,
    pub holds: u32,
    pub longest: Duration,
    pub waits: u32,
    pub waited: Duration,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Status {
    /// Why the reading of backups waits.
    pub waiting: Option<Waiting>,
    /// Why a file or a restore that was asked for waits. The pause of the long reading is not theirs.
    pub asked: Option<Waiting>,
    pub tally: Tally,
}

/// What the files of a repository in a folder say without its lock.
struct Look {
    /// The number of the last transaction.
    transaction: u64,
    locked: bool,
    /// Changes when anything but the lock does.
    signature: u64,
}

fn look(repo: &Path) -> Option<Look> {
    let mut transaction = 0;
    let mut hash = DefaultHasher::new();
    let mut locked = false;
    let data = repo.join("data");
    let last = fs::read_dir(&data)
        .ok()?
        .filter_map(|e| e.ok()?.file_name().to_str()?.parse::<u64>().ok())
        .max();
    let mut folders = vec![repo.to_path_buf(), data.clone()];
    folders.extend(last.map(|n| data.join(n.to_string())));
    for folder in folders {
        let mut entries: Vec<_> = fs::read_dir(folder).ok()?.flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name.starts_with("lock.") {
                locked |= name == "lock.exclusive";
                continue;
            }
            if let Some(n) = name.strip_prefix("index.").and_then(|n| n.parse().ok()) {
                transaction = transaction.max(n);
            }
            let meta = entry.metadata().ok();
            let size = meta.as_ref().map(|m| m.len());
            let changed = meta.and_then(|m| m.modified().ok());
            (name, size, changed).hash(&mut hash);
        }
    }
    Some(Look {
        transaction,
        locked,
        signature: hash.finish(),
    })
}

fn wall() -> i64 {
    let since = SystemTime::now().duration_since(UNIX_EPOCH);
    since.unwrap_or_default().as_secs() as i64
}

#[derive(Default)]
struct Inner {
    pace: Pace,
    schedule: Schedule,
    /// Start times of the archives, newest first, when the newest ended, and the number of the last transaction seen.
    archives: Vec<i64>,
    newest_end: Option<i64>,
    transaction: Option<u64>,
    /// When a backup that was made since the listing was seen to be done.
    seen_end: Option<i64>,
    /// The due time reading paused for last, and the transaction when that pause began.
    window: Option<(i64, Option<u64>)>,
    tally: Tally,
    started: Option<Instant>,
    locked_since: Option<Instant>,
    tries: usize,
    /// What the repository looked like, and since when it has.
    unchanged: Option<(u64, Instant)>,
    /// Calls that are waiting: for the lock, and for a due backup, the long reading and the asked-for apart.
    locked_out: u32,
    paused_long: u32,
    paused_asked: u32,
}

impl Inner {
    fn rhythm(&self) -> Option<Rhythm> {
        let newest = self.archives.first().map(|&listed| {
            let end = self.newest_end.unwrap_or(listed).max(listed);
            match self.seen_end {
                Some(seen) => Newest {
                    start: seen - (end - listed),
                    end: seen,
                },
                None => Newest { start: listed, end },
            }
        });
        due::rhythm(self.schedule, &self.archives, newest)
    }

    /// Nobody waits for the lock any more, or it was taken.
    fn not_locked_out(&mut self) {
        if let Some(since) = self.locked_since.take()
            && since.elapsed() >= WORTH_SAYING
        {
            self.tally.waits += 1;
            self.tally.waited += since.elapsed();
        }
        self.tries = 0;
        self.unchanged = None;
    }
}

pub(crate) struct GivingWay {
    /// `None` for a repository on a server, whose files cannot be seen.
    folder: Option<PathBuf>,
    inner: Mutex<Inner>,
    /// The computer is going to sleep: the repository is not opened.
    asleep: AtomicBool,
    /// How often that has begun. A request that fails while it changes failed because of it.
    sleeps: AtomicU64,
}

/// One call's waiting, from its first try to its end. Dropping it takes back what this call was waiting for.
pub(crate) struct Waiter<'a> {
    giving: &'a GivingWay,
    /// This is the reading of many archives.
    long: bool,
    locked_out: bool,
    paused: bool,
}

impl Waiter<'_> {
    /// Whether to leave the repository alone because a backup is due. The long reading pauses for it; other calls do
    /// only when opening is slow.
    pub fn pause_for_due(&mut self) -> bool {
        let stop = self.giving.due_now(self.long);
        self.set_paused(stop);
        stop
    }

    fn set_paused(&mut self, paused: bool) {
        if paused == self.paused {
            return;
        }
        self.paused = paused;
        let mut inner = self.giving.inner();
        let count = if self.long {
            &mut inner.paused_long
        } else {
            &mut inner.paused_asked
        };
        if paused {
            *count += 1;
        } else {
            *count -= 1;
        }
    }

    /// The lock was not to be had. Returns how long to wait before the next try.
    pub fn locked_out(&mut self) -> Duration {
        let signature = self.giving.look().map(|l| l.signature);
        let mut inner = self.giving.inner();
        if !std::mem::replace(&mut self.locked_out, true) {
            inner.locked_out += 1;
        }
        inner.locked_since.get_or_insert_with(Instant::now);
        match (signature, inner.unchanged) {
            (Some(now), Some((before, _))) if now == before => {}
            (now, _) => inner.unchanged = now.map(|s| (s, Instant::now())),
        }
        let pause = TRIES[inner.tries.min(TRIES.len() - 1)];
        inner.tries += 1;
        Duration::from_millis(pause)
    }

    /// The lock was taken.
    pub fn got_in(&mut self) {
        let mut inner = self.giving.inner();
        if std::mem::take(&mut self.locked_out) {
            inner.locked_out -= 1;
        }
        inner.not_locked_out();
    }
}

impl Drop for Waiter<'_> {
    fn drop(&mut self) {
        self.set_paused(false);
        if self.locked_out {
            let mut inner = self.giving.inner();
            inner.locked_out -= 1;
            // Given up. Others may still be waiting for the same lock.
            if inner.locked_out == 0 {
                inner.not_locked_out();
            }
        }
    }
}

impl GivingWay {
    pub fn new(folder: Option<PathBuf>) -> GivingWay {
        GivingWay {
            folder,
            inner: Mutex::default(),
            asleep: AtomicBool::new(false),
            sleeps: AtomicU64::new(0),
        }
    }

    pub fn set_asleep(&self, asleep: bool) {
        if asleep {
            self.sleeps.fetch_add(1, Ordering::SeqCst);
        }
        self.asleep.store(asleep, Ordering::SeqCst);
    }

    pub fn asleep(&self) -> bool {
        self.asleep.load(Ordering::SeqCst)
    }

    pub fn sleeps(&self) -> u64 {
        self.sleeps.load(Ordering::SeqCst)
    }

    fn inner(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    fn look(&self) -> Option<Look> {
        look(self.folder.as_deref()?)
    }

    pub fn waiter(&self, long: bool) -> Waiter<'_> {
        Waiter {
            giving: self,
            long,
            locked_out: false,
            paused: false,
        }
    }

    pub fn expect(&self, schedule: Schedule) {
        self.inner().schedule = schedule;
    }

    /// The number of the last transaction, to hand to `listed` with the archives listed after this call.
    pub fn transaction(&self) -> Option<u64> {
        self.look().map(|l| l.transaction)
    }

    /// The start times of the archives, and when the newest of them ended.
    pub fn listed(&self, mut times: Vec<Time>, newest_end: Option<Time>, transaction: Option<u64>) {
        times.sort_by(|a, b| b.cmp(a));
        let mut inner = self.inner();
        inner.archives = times.into_iter().map(Time::secs).collect();
        inner.newest_end = newest_end.map(Time::secs);
        inner.transaction = transaction;
        inner.seen_end = None;
    }

    /// Whether the due times count from the end of the last backup.
    pub fn counts_from_end(&self) -> bool {
        matches!(self.inner().schedule, Schedule::Every { .. })
    }

    pub fn start_update(&self) {
        let mut inner = self.inner();
        inner.tally = Tally::default();
        inner.started = Some(Instant::now());
    }

    pub fn end_update(&self) {
        let mut inner = self.inner();
        if let Some(started) = inner.started.take() {
            inner.tally.reading = started.elapsed();
        }
    }

    /// The times of one hold of the lock, from taking it to its release.
    pub fn held(&self, held: Duration) {
        let mut inner = self.inner();
        inner.pace.held(held);
        inner.tally.holds += 1;
        inner.tally.longest = inner.tally.longest.max(held);
    }

    /// How long one request should take at most.
    pub fn slice(&self) -> Duration {
        self.inner().pace.slice()
    }

    /// How long the lock is kept over requests, and how long it stays free after.
    pub fn budget_and_gap(&self) -> (Duration, Duration) {
        let inner = self.inner();
        (inner.pace.budget(), inner.pace.gap())
    }

    fn due_now(&self, long: bool) -> bool {
        if self.inner().rhythm().is_none() {
            return false;
        }
        let look = self.look();
        let now = wall();
        let mut inner = self.inner();
        // A new transaction with the lock free: a backup was made since we last looked.
        if let Some(look) = look.as_ref().filter(|l| !l.locked)
            && inner.transaction.is_some_and(|t| t != look.transaction)
        {
            inner.transaction = Some(look.transaction);
            inner.seen_end = Some(now);
        }
        let Some(due) = inner.rhythm().and_then(|r| r.pause(now)) else {
            return false;
        };
        let transaction = look.as_ref().map(|l| l.transaction);
        if inner.window.is_none_or(|(of, _)| of != due) {
            inner.window = Some((due, transaction));
        }
        // The backup that this pause is for has arrived.
        let arrived = look.is_some_and(|l| {
            !l.locked && inner.window.is_some_and(|(_, then)| then != transaction)
        });
        !arrived && (long || inner.pace.slow())
    }

    pub fn status(&self) -> Status {
        let inner = self.inner();
        let lock = inner
            .locked_since
            .filter(|s| s.elapsed() >= WORTH_SAYING)
            .map(|_| {
                let left = inner
                    .unchanged
                    .is_some_and(|(_, since)| since.elapsed() >= LEFT_BEHIND);
                if left {
                    Waiting::LeftLock
                } else {
                    Waiting::Backup
                }
            });
        let due = |count: u32| (count > 0).then_some(Waiting::Due);
        let mut tally = inner.tally;
        if let Some(started) = inner.started {
            tally.reading = started.elapsed();
        }
        // The wait that is going on counts too.
        if let Some(since) = inner.locked_since
            && since.elapsed() >= WORTH_SAYING
        {
            tally.waits += 1;
            tally.waited += since.elapsed();
        }
        Status {
            waiting: lock.or_else(|| due(inner.paused_long + inner.paused_asked)),
            asked: lock.or_else(|| due(inner.paused_asked)),
            tally,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A repository's files, with the lock of a backup on it.
    fn repo(dir: &Path) {
        fs::create_dir_all(dir.join("data/0")).unwrap();
        fs::create_dir_all(dir.join("lock.exclusive")).unwrap();
        fs::write(dir.join("index.5"), "i").unwrap();
        fs::write(dir.join("data/0/5"), "segment").unwrap();
    }

    fn age(giving: &GivingWay, by: Duration) {
        let mut inner = giving.inner();
        inner.locked_since = inner.locked_since.and_then(|s| s.checked_sub(by));
        inner.unchanged = inner
            .unchanged
            .and_then(|(s, at)| Some((s, at.checked_sub(by)?)));
    }

    #[test]
    fn a_lock_over_a_repository_that_does_not_change_was_left_behind() {
        let temp = tempfile::tempdir().unwrap();
        repo(temp.path());
        let giving = GivingWay::new(Some(temp.path().into()));
        let mut waiter = giving.waiter(true);
        waiter.locked_out();
        assert_eq!(giving.status().waiting, None);
        age(&giving, Duration::from_secs(2));
        assert_eq!(giving.status().waiting, Some(Waiting::Backup));
        let tally = giving.status().tally;
        assert_eq!((tally.waits, tally.waited.as_secs()), (1, 2));
        age(&giving, Duration::from_secs(34 * 60));
        // A segment grows: somebody is writing.
        fs::write(temp.path().join("data/0/5"), "segment, longer").unwrap();
        waiter.locked_out();
        age(&giving, Duration::from_secs(34 * 60));
        assert_eq!(giving.status().waiting, Some(Waiting::Backup));
        // Our own tries come and go beside the lock.
        fs::create_dir(temp.path().join("lock.exclusive.x1.tmp")).unwrap();
        waiter.locked_out();
        age(&giving, Duration::from_secs(60));
        assert_eq!(giving.status().waiting, Some(Waiting::LeftLock));
        waiter.got_in();
        assert_eq!(giving.status().waiting, None);
    }
}
