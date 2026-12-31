//! Comparing a backup with the files on the disk now.

use std::collections::HashSet;
use std::fs;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use crate::{BackupPath, BackupTarget, Entry, Kind, Time};

/// Where the files of a backup are on this computer. Borg stores `/home/ada/x` as `home/ada/x`, so this is `/`,
/// unless the backup was made from another folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LiveRoot(PathBuf);

/// A backed-up entry against the disk now.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Difference {
    Same,
    /// Another time, size, kind, permission or link target. Contents are not read.
    ChangedSince,
    /// In the backup, not on the disk.
    DeletedSince,
    /// On the disk, not in the backup.
    NewSince,
    /// The disk could not be read there.
    Unreadable,
}

/// `borg list` rounds times to microseconds, so an index made with it can be this far off, in nanoseconds.
pub(crate) const NEARLY: u64 = 2000;

impl LiveRoot {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        LiveRoot(root.into())
    }

    pub fn path_of(&self, path: &BackupPath) -> PathBuf {
        self.0.join(path.to_path())
    }

    /// The backup path of a file on this computer; `None` when it is not below the root.
    pub fn backup_path(&self, live: &Path) -> Option<BackupPath> {
        Some(BackupPath::from_path(live.strip_prefix(&self.0).ok()?))
    }

    /// One entry against the disk. A folder is compared by itself (there, a folder, same permissions), not by what is
    /// in it; see `Index::compare_folder_deep`.
    pub fn compare(&self, entry: &Entry) -> Difference {
        let path = self.path_of(&entry.path);
        let meta = match fs::symlink_metadata(&path) {
            Ok(meta) => meta,
            Err(e)
                if matches!(
                    e.kind(),
                    std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory
                ) =>
            {
                return Difference::DeletedSince;
            }
            Err(_) => return Difference::Unreadable,
        };
        let now = live_entry(entry.path.clone(), &path, &meta);
        let same = now.kind == entry.kind
            && match entry.kind {
                // A folder that is only the way to the backup has no times and permissions.
                Kind::Folder => entry.mtime.is_none() || now.mode == entry.mode,
                Kind::Symlink => now.target == entry.target,
                _ => {
                    let times = now
                        .mtime
                        .unwrap_or_default()
                        .0
                        .abs_diff(entry.mtime.unwrap_or_default().0);
                    now.mode == entry.mode && now.size == entry.size && times < NEARLY
                }
            };
        if same {
            Difference::Same
        } else {
            Difference::ChangedSince
        }
    }

    pub(crate) fn compare_folder(
        &self,
        folder: &BackupPath,
        listed: Vec<Entry>,
    ) -> Vec<(Entry, Difference)> {
        let names: HashSet<Vec<u8>> = listed.iter().map(|e| e.name().to_vec()).collect();
        let mut out: Vec<(Entry, Difference)> = listed
            .into_iter()
            .map(|e| {
                let difference = self.compare(&e);
                (e, difference)
            })
            .collect();
        let mut new: Vec<Entry> = fs::read_dir(self.path_of(folder))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|f| !names.contains(f.file_name().as_bytes()))
            .filter_map(|f| {
                Some(live_entry(
                    folder.join(f.file_name().as_bytes()),
                    &f.path(),
                    &f.metadata().ok()?,
                ))
            })
            .collect();
        new.sort_by_cached_key(|e| {
            (
                e.kind != Kind::Folder,
                String::from_utf8_lossy(e.name()).to_lowercase(),
            )
        });
        out.extend(new.into_iter().map(|e| (e, Difference::NewSince)));
        out
    }
}

/// A file on the disk as an entry. The names of its owner are left empty, and so is the size of a folder.
fn live_entry(path: BackupPath, live: &Path, meta: &fs::Metadata) -> Entry {
    let kind = match meta.mode() & libc::S_IFMT {
        libc::S_IFDIR => Kind::Folder,
        libc::S_IFREG => Kind::File,
        libc::S_IFLNK => Kind::Symlink,
        _ => Kind::Other,
    };
    let target = match kind {
        Kind::Symlink => fs::read_link(live)
            .ok()
            .map(|t| BackupTarget(t.into_os_string().into_vec())),
        _ => None,
    };
    Entry {
        path,
        kind,
        size: if kind == Kind::File { meta.size() } else { 0 },
        files: 0,
        mtime: Some(Time(
            meta.mtime()
                .saturating_mul(1_000_000_000)
                .saturating_add(meta.mtime_nsec()),
        )),
        mode: meta.mode(),
        uid: meta.uid(),
        gid: meta.gid(),
        user: String::new(),
        group: String::new(),
        target,
        hard_link: kind == Kind::File && meta.nlink() > 1,
    }
}

impl Default for LiveRoot {
    fn default() -> Self {
        LiveRoot("/".into())
    }
}
