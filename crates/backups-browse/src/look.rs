//! Keeps the index up to date while the folders are there, so that new backups show and deleted ones go without the
//! window.

use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

use backups_core::{Cancel, Location};

use crate::fs::Shared;
use crate::reading::Reading;

const TICK: Duration = Duration::from_secs(2);

/// Changes with every change of a repository in a folder: borg numbers its index anew each time it writes.
fn stamp(repository: &Path) -> Option<u64> {
    let names = fs::read_dir(repository).ok()?.flatten();
    let number = |name: std::ffi::OsString| name.to_str()?.strip_prefix("index.")?.parse().ok();
    names.filter_map(|e| number(e.file_name())).max()
}

/// Reads what is new, on a thread of its own, until `end` is canceled. A server is asked every `server` at most, and
/// only while the folders are used.
pub(crate) fn watch(
    reading: Arc<Reading>,
    shared: Arc<Shared>,
    location: Location,
    server: Duration,
    end: Cancel,
) -> std::io::Result<()> {
    let watch = move || {
        let folder = location.local_path().map(std::path::PathBuf::from);
        let mut seen = None;
        let mut looked: Option<Instant> = None;
        while !end.is_canceled() {
            let now = folder.as_deref().and_then(stamp);
            let due = match (&folder, looked) {
                (Some(_), looked) => now.is_some() && (looked.is_none() || now != seen),
                (None, None) => true,
                (None, Some(at)) => at.elapsed() >= server && shared.used_since(at),
            };
            if due {
                (seen, looked) = (now, Some(Instant::now()));
                reading.update(&end);
            }
            std::thread::sleep(TICK);
        }
    };
    let thread = std::thread::Builder::new().name("look".into());
    thread.spawn(watch).map(|_| ())
}
