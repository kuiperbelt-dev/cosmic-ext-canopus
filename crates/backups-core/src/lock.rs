//! The one lock for all writing: whoever holds it is the run that is going on.

use std::fs::{File, OpenOptions, TryLockError};
use std::io;
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const NAME: &str = "run.lock";

/// Held until the last copy is dropped, or the process ends.
#[derive(Clone, Debug)]
pub struct RunLock(#[allow(dead_code)] Arc<File>);

impl RunLock {
    /// The lock in the folder `dir`, which is made. `None` when another holds it.
    pub fn take(dir: &Path) -> io::Result<Option<RunLock>> {
        std::fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(dir)?;
        let file = OpenOptions::new()
            .write(true)
            .create(true)
            .truncate(false)
            .mode(0o600)
            .open(dir.join(NAME))?;
        // `held` takes a shared lock for a moment, which is no run.
        let start = Instant::now();
        loop {
            match file.try_lock() {
                Ok(()) => return Ok(Some(RunLock(Arc::new(file)))),
                Err(TryLockError::WouldBlock) if start.elapsed() < Duration::from_millis(100) => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(TryLockError::WouldBlock) => return Ok(None),
                Err(TryLockError::Error(e)) => return Err(e),
            }
        }
    }

    /// Whether a run holds the lock in `dir`.
    pub fn held(dir: &Path) -> bool {
        let Ok(file) = File::open(dir.join(NAME)) else {
            return false;
        };
        matches!(file.try_lock_shared(), Err(TryLockError::WouldBlock))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn one_holds_it_at_a_time() {
        let temp = tempfile::tempdir().unwrap();
        assert!(!RunLock::held(temp.path()));
        let held = RunLock::take(temp.path()).unwrap().unwrap();
        let copy = held.clone();
        assert!(RunLock::held(temp.path()));
        assert!(RunLock::take(temp.path()).unwrap().is_none());
        drop(held);
        assert!(RunLock::held(temp.path()));
        drop(copy);
        // A program another test is starting shares the open file for an instant; `take` waits for that.
        assert!(RunLock::take(temp.path()).unwrap().is_some());
    }
}
