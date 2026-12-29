//! The desktop's Trash, as the freedesktop.org specification describes it. Things are only ever moved there.

use std::ffi::{OsStr, OsString};
use std::fs::{self, DirBuilder, File};
use std::io::{self, Write};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use crate::fsat::{move_new, stat, sync_file, sync_folder};

pub struct Trash {
    /// `$XDG_DATA_HOME`.
    pub data_home: PathBuf,
}

fn user() -> u32 {
    // SAFETY: cannot fail and touches nothing.
    unsafe { libc::getuid() }
}

fn private_dirs(path: &Path) -> io::Result<()> {
    DirBuilder::new().recursive(true).mode(0o700).create(path)
}

/// The device of `path`, or of the nearest folder above it that exists.
fn device(path: &Path) -> io::Result<u64> {
    for p in path.ancestors() {
        if let Some(m) = stat(p)? {
            return Ok(if m.is_symlink() {
                fs::metadata(p)?.dev()
            } else {
                m.dev()
            });
        }
    }
    Err(io::ErrorKind::NotFound.into())
}

/// The bytes of a path as a `.trashinfo` file writes them.
fn encode(path: &[u8]) -> String {
    path.iter()
        .map(|&b| {
            if b.is_ascii_alphanumeric() || b"-._~/".contains(&b) {
                char::from(b).to_string()
            } else {
                format!("%{b:02X}")
            }
        })
        .collect()
}

/// The local time, as `2027-03-10T15:00:00`.
fn local_time(now: SystemTime) -> String {
    let secs = now
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as libc::time_t);
    // SAFETY: both pointers are to values of the right type that live through the call.
    let tm = unsafe {
        let mut tm: libc::tm = std::mem::zeroed();
        libc::localtime_r(&secs, &mut tm);
        tm
    };
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}",
        tm.tm_year + 1900,
        tm.tm_mon + 1,
        tm.tm_mday,
        tm.tm_hour,
        tm.tm_min,
        tm.tm_sec
    )
}

impl Trash {
    /// The Trash that is on the same disk as `original`, made if needed, and the folder the paths in it start from.
    fn folder(&self, original: &Path) -> io::Result<(PathBuf, Option<PathBuf>)> {
        let parent = original.parent().ok_or(io::ErrorKind::InvalidInput)?;
        let dev = device(parent)?;
        if device(&self.data_home)? == dev {
            return Ok((self.data_home.join("Trash"), None));
        }
        // The top of the disk the file is on.
        let mut top = parent;
        while let Some(up) = top.parent()
            && device(up)? == dev
        {
            top = up;
        }
        let shared = top.join(".Trash");
        let trash = match stat(&shared)? {
            Some(m) if m.is_dir() && m.mode() & 0o1000 != 0 => shared.join(user().to_string()),
            _ => top.join(format!(".Trash-{}", user())),
        };
        Ok((trash, Some(top.to_path_buf())))
    }

    /// Moves `from`, which is the file known as `original`, into the Trash. Returns where it is now. On an error it is
    /// still where it was. `about` is told where it goes, after its `.trashinfo` file is on the disk and before it
    /// moves; an error from it stops the move.
    pub fn put(
        &self,
        from: &Path,
        original: &Path,
        about: &mut dyn FnMut(&Path) -> io::Result<()>,
    ) -> io::Result<PathBuf> {
        let (trash, top) = self.folder(original)?;
        private_dirs(&trash)?;
        // Another user's folder, or a link, is not a Trash to write to.
        let m = fs::symlink_metadata(&trash)?;
        if top.is_some() && (!m.is_dir() || m.uid() != user()) {
            return Err(io::ErrorKind::PermissionDenied.into());
        }
        let (files, info) = (trash.join("files"), trash.join("info"));
        private_dirs(&files)?;
        private_dirs(&info)?;
        sync_folder(&trash);

        let written = match &top {
            Some(top) => original.strip_prefix(top).unwrap_or(original),
            None => original,
        };
        let text = format!(
            "[Trash Info]\nPath={}\nDeletionDate={}\n",
            encode(written.as_os_str().as_bytes()),
            local_time(SystemTime::now())
        );
        let name = original.file_name().ok_or(io::ErrorKind::InvalidInput)?;
        for n in 1..10_000 {
            let name = numbered(name, n);
            let mut info_name = name.clone();
            info_name.push(".trashinfo");
            let info_path = info.join(info_name);
            let mut file = match File::create_new(&info_path) {
                Ok(file) => file,
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            };
            let to = files.join(&name);
            let moved = file
                .write_all(text.as_bytes())
                .and_then(|()| sync_file(&file, "trashinfo"))
                .map(|()| sync_folder(&info))
                .and_then(|()| about(&to))
                .and_then(|()| move_new(from, &to));
            match moved {
                Ok(()) => return Ok(to),
                Err(e) => {
                    fs::remove_file(&info_path)?;
                    if e.kind() != io::ErrorKind::AlreadyExists {
                        return Err(e);
                    }
                }
            }
        }
        Err(io::ErrorKind::AlreadyExists.into())
    }

    /// Brings back what `put` moved, when nothing has taken its place.
    pub fn take_back(&self, trashed: &Path, to: &Path) -> io::Result<()> {
        move_new(trashed, to)?;
        if let (Some(files), Some(name)) = (trashed.parent(), trashed.file_name()) {
            let mut info = name.to_owned();
            info.push(".trashinfo");
            fs::remove_file(files.with_file_name("info").join(info))?;
        }
        Ok(())
    }
}

/// `name`, then `name.2`, `name.3`, cut short enough to take `.trashinfo`.
fn numbered(name: &OsStr, n: u32) -> OsString {
    let mut out = name.as_bytes().to_vec();
    out.truncate(230);
    if n > 1 {
        out.extend_from_slice(format!(".{n}").as_bytes());
    }
    OsString::from_vec(out)
}

/// Makes a tree removable by its owner: every folder readable and writable.
pub fn open_up(path: &Path) -> io::Result<()> {
    let m = fs::symlink_metadata(path)?;
    if !m.is_dir() {
        return Ok(());
    }
    if m.mode() & 0o700 != 0o700 {
        fs::set_permissions(path, fs::Permissions::from_mode(m.mode() & 0o7777 | 0o700))?;
    }
    for entry in fs::read_dir(path)? {
        open_up(&entry?.path())?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_are_written_as_the_specification_says() {
        assert_eq!(
            encode(b"/home/ada/a b%\n\xe9.md"),
            "/home/ada/a%20b%25%0A%E9.md"
        );
    }

    #[test]
    fn a_second_file_of_one_name_gets_its_own_place_and_can_come_back() {
        let dir = tempfile::tempdir().unwrap();
        let trash = Trash {
            data_home: dir.path().join("data"),
        };
        let file = dir.path().join("x");
        for text in ["one", "two"] {
            fs::write(&file, text).unwrap();
            trash.put(&file, &file, &mut |_| Ok(())).unwrap();
        }
        let files = dir.path().join("data/Trash/files");
        assert_eq!(fs::read_to_string(files.join("x")).unwrap(), "one");
        assert_eq!(fs::read_to_string(files.join("x.2")).unwrap(), "two");
        trash.take_back(&files.join("x.2"), &file).unwrap();
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
        assert!(!dir.path().join("data/Trash/info/x.2.trashinfo").exists());
        // Something is there again: nothing is overwritten.
        assert!(trash.take_back(&files.join("x"), &file).is_err());
        assert_eq!(fs::read_to_string(&file).unwrap(), "two");
    }
}
