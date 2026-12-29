//! The app's own record of how reading went: times, counts and durations. No names and no addresses.

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::Path;

use backups_core::Tally;

const NAME: &str = "reading.log";
/// Above this the log is kept aside as `reading.log.1` and begun anew.
const LIMIT: u64 = 128 * 1024;

/// The numbers of one reading, as a line of the log.
pub fn numbers(t: &Tally) -> String {
    format!(
        "{:.1} s, {} holds, longest {:.2} s, {} waits of {:.1} s",
        t.reading.as_secs_f64(),
        t.holds,
        t.longest.as_secs_f64(),
        t.waits,
        t.waited.as_secs_f64()
    )
}

/// Adds a line, with the date and time, to the log in `folder`.
pub fn append(folder: &Path, line: &str) -> io::Result<()> {
    fs::DirBuilder::new()
        .recursive(true)
        .mode(0o700)
        .create(folder)?;
    let path = folder.join(NAME);
    if fs::metadata(&path).is_ok_and(|m| m.len() >= LIMIT) {
        fs::rename(&path, folder.join(format!("{NAME}.1")))?;
    }
    let mut file = fs::OpenOptions::new()
        .append(true)
        .create(true)
        .mode(0o600)
        .open(path)?;
    let when = chrono::Utc::now().format("%Y-%m-%dT%H:%M:%S%.3fZ");
    writeln!(file, "{when} {line}")
}
