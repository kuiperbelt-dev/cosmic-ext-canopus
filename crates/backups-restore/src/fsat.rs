//! File operations that stay inside a folder held open, so that a link put on the way cannot send them elsewhere.

use std::ffi::{CString, OsStr, OsString};
use std::fs::{self, File, Metadata, OpenOptions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

/// A folder held open. It stays the same folder when names above it change.
pub struct Dir(File);

impl Dir {
    /// Opens a folder, following links in `path`.
    pub fn open(path: &Path) -> io::Result<Dir> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY)
            .open(path)
            .map(Dir)
    }

    /// Opens a folder in this one; a link is refused.
    pub fn child(&self, name: &OsStr) -> io::Result<Dir> {
        OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_PATH | libc::O_DIRECTORY | libc::O_NOFOLLOW)
            .open(self.at(name))
            .map(Dir)
    }

    /// A path to `name` in this folder. Calls that do not follow a last link are safe with it.
    pub fn at(&self, name: &OsStr) -> PathBuf {
        self.path().join(name)
    }

    /// A path to this folder itself.
    pub fn path(&self) -> PathBuf {
        PathBuf::from(format!("/proc/self/fd/{}", self.0.as_raw_fd()))
    }

    pub fn device(&self) -> io::Result<u64> {
        Ok(self.0.metadata()?.dev())
    }

    /// What `name` is, not following a link; `None` when there is nothing.
    pub fn stat(&self, name: &OsStr) -> io::Result<Option<Metadata>> {
        stat(&self.at(name))
    }
}

/// What reaches the disk and in which order, seen by the tests.
#[cfg(test)]
pub mod seen {
    use std::cell::RefCell;

    thread_local! {
        static EVENTS: RefCell<Vec<String>> = RefCell::default();
    }

    pub fn event(text: String) {
        EVENTS.with_borrow_mut(|e| e.push(text));
    }

    pub fn take() -> Vec<String> {
        EVENTS.take()
    }
}

macro_rules! saw {
    ($($part:tt)*) => {
        #[cfg(test)]
        $crate::fsat::seen::event(format!($($part)*));
    };
}
pub(crate) use saw;

/// Writes out everything on the disk that holds `path`: contents, names and attributes.
pub fn sync_filesystem(path: &Path) -> io::Result<()> {
    let dir = File::open(path)?;
    // SAFETY: the descriptor is open for as long as `dir` lives.
    check(unsafe { libc::syncfs(dir.as_raw_fd()) })?;
    saw!("sync disk");
    Ok(())
}

pub fn sync_file(file: &File, what: &str) -> io::Result<()> {
    file.sync_all()?;
    saw!("sync {what}");
    let _ = what;
    Ok(())
}

/// Writes out the names in a folder, so that a move in or out of it lasts. A folder that cannot be opened or synced
/// is left to the system: the move itself has happened.
pub fn sync_folder(path: &Path) {
    if File::open(path).and_then(|d| d.sync_all()).is_ok() {
        saw!("sync folder");
    }
}

pub fn stat(path: &Path) -> io::Result<Option<Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(m) => Ok(Some(m)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

fn c(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}

fn check(result: libc::c_int) -> io::Result<()> {
    if result == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Renames, failing with `AlreadyExists` when something is at `to`, and syncs both folders. A folder without write
/// permission is given it for the move, which changing its parent needs.
pub fn move_new(from: &Path, to: &Path) -> io::Result<()> {
    rename_new(from, to)?;
    saw!(
        "move {}",
        to.file_name().unwrap_or_default().to_string_lossy()
    );
    for folder in [to.parent(), from.parent()].into_iter().flatten() {
        sync_folder(folder);
    }
    Ok(())
}

fn rename_new(from: &Path, to: &Path) -> io::Result<()> {
    let (a, b) = (c(from)?, c(to)?);
    let rename = || {
        // SAFETY: both are C strings that live through the call.
        check(unsafe {
            libc::renameat2(
                libc::AT_FDCWD,
                a.as_ptr(),
                libc::AT_FDCWD,
                b.as_ptr(),
                libc::RENAME_NOREPLACE,
            )
        })
    };
    let mode = match stat(from)? {
        Some(m) if m.is_dir() && m.mode() & 0o200 == 0 => m.mode() & 0o7777,
        _ => return rename(),
    };
    fs::set_permissions(from, fs::Permissions::from_mode(mode | 0o200))?;
    let renamed = rename();
    let now = if renamed.is_ok() { to } else { from };
    fs::set_permissions(now, fs::Permissions::from_mode(mode))?;
    renamed
}

pub fn writable(dir: &Path) -> bool {
    let Ok(path) = c(dir) else { return false };
    // SAFETY: a C string that lives through the call.
    unsafe { libc::access(path.as_ptr(), libc::W_OK | libc::X_OK) == 0 }
}

/// Which file system holds `path`.
pub fn file_system(path: &Path) -> io::Result<u64> {
    let path = c(path)?;
    // SAFETY: a C string and a struct of the right type, filled by the call.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    check(unsafe { libc::statvfs(path.as_ptr(), &mut s) })?;
    Ok(s.f_fsid)
}

/// Stands for a file system that cannot rename without overwriting.
#[cfg(test)]
pub mod refuse {
    thread_local! {
        pub static MOVES: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }
}

/// Whether files can be moved in `folder` without overwriting, which some file systems, NFS among them, cannot do.
/// Tried with a file of its own, which is removed again.
pub fn moves_safely(folder: &Path) -> io::Result<bool> {
    let (from, to) = (folder.join("probe"), folder.join("probed"));
    File::create_new(&from)?;
    let moved = rename_new(&from, &to);
    #[cfg(test)]
    let moved = match refuse::MOVES.get() {
        true => Err(io::Error::from_raw_os_error(libc::EINVAL)),
        false => moved,
    };
    for path in [&from, &to] {
        match fs::remove_file(path) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    match moved {
        Ok(()) => Ok(true),
        Err(e)
            if matches!(
                e.raw_os_error(),
                Some(libc::EINVAL | libc::ENOSYS | libc::EOPNOTSUPP)
            ) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

/// Bytes a user can still write where `path` is.
pub fn free_space(path: &Path) -> io::Result<u64> {
    let path = c(path)?;
    // SAFETY: a C string and a struct of the right type, filled by the call.
    let mut s: libc::statvfs = unsafe { std::mem::zeroed() };
    check(unsafe { libc::statvfs(path.as_ptr(), &mut s) })?;
    Ok(s.f_bavail.saturating_mul(s.f_frsize))
}

/// `name` with `label` in brackets before its ending, and a number from the second on: `plan (Mar 8) 2.md`.
pub fn labeled(name: &OsStr, label: &str, number: u32, folder: bool) -> OsString {
    let name = name.as_bytes();
    let dot = match name.iter().rposition(|b| *b == b'.') {
        Some(at) if at > 0 && !folder && name.len() - at <= 16 => at,
        _ => name.len(),
    };
    let (stem, ending) = name.split_at(dot);
    let label: String = label
        .chars()
        .map(|c| if c == '/' || c == '\0' { '-' } else { c })
        .take(60)
        .collect();
    let mut tail = match number {
        0 | 1 => format!(" ({label})"),
        n => format!(" ({label}) {n}"),
    }
    .into_bytes();
    tail.extend_from_slice(ending);
    // A name may hold 255 bytes. The stem gives way, between characters where it is text.
    let mut keep = stem.len().min(255usize.saturating_sub(tail.len()));
    while keep > 0 && keep < stem.len() && stem[keep] & 0xc0 == 0x80 {
        keep -= 1;
    }
    let mut out = stem[..keep].to_vec();
    out.extend_from_slice(&tail);
    OsString::from_vec(out)
}
