//! Copying a staged tree to another disk, for a folder that has a disk mounted inside it.

use std::collections::HashMap;
use std::ffi::{CString, OsStr};
use std::fs::{self, File, FileTimes, OpenOptions};
use std::io;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};

use backups_core::Cancel;

fn c(path: &Path) -> io::Result<CString> {
    CString::new(path.as_os_str().as_bytes()).map_err(|_| io::ErrorKind::InvalidInput.into())
}

/// Copies extended attributes, which include access lists. Those the user may not set are left out.
fn attributes(from: &Path, to: &Path) -> io::Result<()> {
    let (from, to) = (c(from)?, c(to)?);
    let mut names = vec![0u8; 64 * 1024];
    let mut value = vec![0u8; 64 * 1024];
    // SAFETY: C strings and buffers that are as long as said.
    let n = unsafe { libc::llistxattr(from.as_ptr(), names.as_mut_ptr().cast(), names.len()) };
    let Ok(n) = usize::try_from(n) else {
        return Ok(());
    };
    for name in names[..n].split(|b| *b == 0).filter(|n| !n.is_empty()) {
        let name = CString::new(name).map_err(|_| io::ErrorKind::InvalidData)?;
        // SAFETY: as above.
        unsafe {
            let len = libc::lgetxattr(
                from.as_ptr(),
                name.as_ptr(),
                value.as_mut_ptr().cast(),
                value.len(),
            );
            if let Ok(len) = usize::try_from(len)
                && libc::lsetxattr(to.as_ptr(), name.as_ptr(), value.as_ptr().cast(), len, 0) != 0
            {
                let e = io::Error::last_os_error();
                if e.raw_os_error() != Some(libc::EPERM) {
                    return Err(e);
                }
            }
        }
    }
    Ok(())
}

fn set_time(path: &Path, m: &fs::Metadata) -> io::Result<()> {
    let time = [
        libc::timespec {
            tv_sec: 0,
            tv_nsec: libc::UTIME_OMIT,
        },
        libc::timespec {
            tv_sec: m.mtime(),
            tv_nsec: m.mtime_nsec(),
        },
    ];
    let path = c(path)?;
    // SAFETY: a C string and two times.
    let done = unsafe {
        libc::utimensat(
            libc::AT_FDCWD,
            path.as_ptr(),
            time.as_ptr(),
            libc::AT_SYMLINK_NOFOLLOW,
        )
    };
    if done == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Copies `from` to `to`, which must not exist: contents, kinds, permissions, times, attributes and hard links within
/// the tree. Links are copied, never followed.
pub fn copy_tree(from: &Path, to: &Path, cancel: &Cancel) -> io::Result<()> {
    copy(from, to, cancel, &mut HashMap::new())
}

fn copy(
    from: &Path,
    to: &Path,
    cancel: &Cancel,
    links: &mut HashMap<u64, PathBuf>,
) -> io::Result<()> {
    if cancel.is_canceled() {
        return Err(io::ErrorKind::Interrupted.into());
    }
    let m = fs::symlink_metadata(from)?;
    let kind = m.file_type();
    if !kind.is_dir() && m.nlink() > 1 {
        if let Some(first) = links.get(&m.ino()) {
            return fs::hard_link(first, to);
        }
        links.insert(m.ino(), to.to_path_buf());
    }
    if kind.is_dir() {
        fs::create_dir(to)?;
        for entry in fs::read_dir(from)? {
            let name = entry?.file_name();
            let name: &OsStr = &name;
            copy(&from.join(name), &to.join(name), cancel, links)?;
        }
    } else if kind.is_symlink() {
        symlink(fs::read_link(from)?, to)?;
    } else if kind.is_file() {
        let mut out = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(to)?;
        io::copy(&mut File::open(from)?, &mut out)?;
        out.set_times(FileTimes::new().set_modified(m.modified()?))?;
    } else {
        return Err(io::ErrorKind::Unsupported.into());
    }
    attributes(from, to)?;
    if !kind.is_symlink() {
        fs::set_permissions(to, fs::Permissions::from_mode(m.mode() & 0o7777))?;
    }
    set_time(to, &m)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    #[test]
    fn a_copy_keeps_what_a_move_would() {
        let dir = tempfile::tempdir().unwrap();
        let from = dir.path().join("from");
        fs::create_dir_all(from.join("sub")).unwrap();
        fs::write(from.join("sub/a"), "contents").unwrap();
        fs::hard_link(from.join("sub/a"), from.join("b")).unwrap();
        symlink("/nowhere", from.join("link")).unwrap();
        fs::set_permissions(from.join("sub/a"), fs::Permissions::from_mode(0o640)).unwrap();
        let old = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_800_000_000);
        File::open(from.join("sub/a"))
            .unwrap()
            .set_times(FileTimes::new().set_modified(old))
            .unwrap();
        File::open(from.join("sub"))
            .unwrap()
            .set_times(FileTimes::new().set_modified(old))
            .unwrap();
        fs::set_permissions(from.join("sub"), fs::Permissions::from_mode(0o550)).unwrap();

        let to = dir.path().join("to");
        copy_tree(&from, &to, &Cancel::new()).unwrap();

        assert_eq!(fs::read_to_string(to.join("sub/a")).unwrap(), "contents");
        let (a, b) = (
            fs::metadata(to.join("sub/a")).unwrap(),
            fs::metadata(to.join("b")).unwrap(),
        );
        assert_eq!(a.ino(), b.ino());
        assert_eq!(a.mode() & 0o777, 0o640);
        assert_eq!(a.mtime(), 1_800_000_000);
        let sub = fs::metadata(to.join("sub")).unwrap();
        assert_eq!(sub.mode() & 0o777, 0o550);
        assert_eq!(sub.mtime(), 1_800_000_000);
        assert_eq!(
            fs::read_link(to.join("link")).unwrap(),
            Path::new("/nowhere")
        );
        let canceled = Cancel::new();
        canceled.cancel();
        assert!(copy_tree(&from, &dir.path().join("no"), &canceled).is_err());
        assert!(!dir.path().join("no").exists());
        for p in [from.join("sub"), to.join("sub")] {
            fs::set_permissions(p, fs::Permissions::from_mode(0o750)).unwrap();
        }
    }
}
