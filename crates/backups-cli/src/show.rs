//! How things look in the terminal.

use backups_core::say;
use std::io::{BufRead, Write};
use std::os::fd::AsRawFd;

use backups_core::{Entry, Kind, Result, Secret, Time};

/// Local time, to the second.
pub fn time(t: Time) -> String {
    let secs = t.secs();
    // SAFETY: both pointers are valid, and `tm` is only read when it was filled in.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        if libc::localtime_r(&secs, &mut tm).is_null() {
            return format!("@{secs}");
        }
        tm
    };
    format!(
        "{}-{:02}-{:02} {:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

pub fn bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "kB", "MB", "GB", "TB"];
    let (mut value, mut unit) = (n as f64, 0);
    while value >= 999.95 && unit < UNITS.len() - 1 {
        value /= 1000.0;
        unit += 1;
    }
    if unit == 0 {
        format!("{n} B")
    } else {
        format!("{value:.1} {}", UNITS[unit])
    }
}

/// A name in one line, without anything a terminal would act on.
pub fn name(name: &[u8]) -> String {
    let mut out = String::new();
    for part in name.utf8_chunks() {
        for c in part.valid().chars() {
            match c {
                '\\' => out.push_str("\\\\"),
                c if c.is_control() => out.extend(c.escape_default()),
                c => out.push(c),
            }
        }
        part.invalid()
            .iter()
            .for_each(|b| out.push_str(&format!("\\x{b:02x}")));
    }
    out
}

/// One line about a file, with `name` at its end.
pub fn entry(e: &Entry, shown: &str) -> String {
    let kind = match e.kind {
        Kind::Folder => 'd',
        Kind::File => '-',
        Kind::Symlink => 'l',
        Kind::Other => '?',
    };
    let mtime = e.mtime.map_or_else(|| "-".to_string(), time);
    let slash = if e.kind == Kind::Folder && !shown.is_empty() {
        "/"
    } else {
        ""
    };
    let target = e
        .target
        .as_ref()
        .map(|t| format!(" -> {}", name(&t.0)))
        .unwrap_or_default();
    format!(
        "{kind}{:04o} {:>9} {mtime:>19}  {shown}{slash}{target}",
        e.mode & 0o7777,
        bytes(e.size)
    )
    .trim_end()
    .to_string()
}

/// Reads a line from the terminal without showing it.
pub fn ask(prompt: &str) -> Result<Secret> {
    let input = std::io::stdin();
    let fd = input.as_raw_fd();
    // Not `eprint!`, which panics when it cannot write.
    let mut terminal = std::io::stderr();
    terminal.write_all(prompt.as_bytes())?;
    terminal.flush()?;
    // SAFETY: `before` is filled in by the first call, which is checked.
    let before = unsafe {
        let mut before: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut before) != 0 {
            return Err(std::io::Error::last_os_error().into());
        }
        let mut quiet = before;
        quiet.c_lflag &= !libc::ECHO;
        libc::tcsetattr(fd, libc::TCSAFLUSH, &quiet);
        before
    };
    let mut line = Vec::with_capacity(4096);
    let read = input.lock().read_until(b'\n', &mut line);
    // SAFETY: the settings from above.
    unsafe { libc::tcsetattr(fd, libc::TCSAFLUSH, &before) };
    say!("");
    read?;
    if line.last() == Some(&b'\n') {
        line.pop();
    }
    Ok(Secret::new(line))
}
