//! A made-up archive kept as a folder of files, standing in for the index and the session, and a target tree beside it.
//! Archive path `home/ada/x` is on the computer at `<root>/home/ada/x`.

#![allow(clippy::disallowed_methods, dead_code)]

use std::fs::{self, File, FileTimes};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, UNIX_EPOCH};

use backups_core::*;
use backups_restore::*;

pub const OLD: i64 = 1_800_000_000;
pub const NEW: i64 = 1_810_000_000;
pub const LABEL: &str = "Mar 8, 11 PM";

pub struct World {
    pub dir: tempfile::TempDir,
}

impl World {
    pub fn new() -> World {
        let dir = tempfile::tempdir().unwrap();
        for sub in ["snapshot/home/ada", "root/home/ada", "app", "data"] {
            fs::create_dir_all(dir.path().join(sub)).unwrap();
        }
        World { dir }
    }

    /// A path in the archive's files.
    pub fn snap(&self, path: &str) -> PathBuf {
        self.dir.path().join("snapshot").join(path)
    }

    /// A path on the computer, with the temp folder's own links resolved.
    pub fn live(&self, path: &str) -> PathBuf {
        fs::canonicalize(self.dir.path())
            .unwrap()
            .join("root")
            .join(path)
    }

    pub fn data_home(&self) -> PathBuf {
        self.dir.path().join("data")
    }

    pub fn restorer(&self) -> Restorer {
        Restorer::new(
            &AppDirs::below(&self.dir.path().join("app")),
            self.data_home(),
        )
    }

    pub fn plan(&self, paths: &[&str], target: Target) -> Plan {
        let request = Request {
            archive: ArchiveId([7; 32]),
            paths: paths.iter().map(|p| BackupPath::from(*p)).collect(),
            target,
            label: LABEL.into(),
        };
        plan(
            self,
            &LiveRoot::new(self.dir.path().join("root")),
            &request,
            &Cancel::new(),
        )
        .unwrap()
    }

    pub fn run(&self, plan: &Plan) -> Report {
        self.restorer()
            .run(self, plan, &Cancel::new(), &mut |_| {})
            .unwrap()
    }

    /// Every folder a restore could have left a staging folder in, and the app's notes.
    pub fn assert_no_staging(&self) {
        fn walk(dir: &Path) {
            for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
                let name = entry.file_name();
                assert!(
                    !name.as_bytes().starts_with(b".backups-restore-"),
                    "staging left in {}",
                    dir.display()
                );
                if entry.file_type().unwrap().is_dir() {
                    walk(&entry.path());
                }
            }
        }
        walk(self.dir.path());
        let notes = fs::read_dir(self.dir.path().join("app/data/restore"))
            .into_iter()
            .flatten()
            .flatten()
            .filter(|e| e.file_name().as_bytes().starts_with(b"staging-"))
            .count();
        assert_eq!(notes, 0, "notes left");
    }

    fn entry_at(&self, path: &BackupPath) -> Result<Entry> {
        let file = self.dir.path().join("snapshot").join(path.to_path());
        let m = fs::symlink_metadata(&file).map_err(|_| Error::NoSuchPath)?;
        let kind = if m.is_dir() {
            Kind::Folder
        } else if m.is_symlink() {
            Kind::Symlink
        } else if m.is_file() {
            Kind::File
        } else {
            Kind::Other
        };
        let (mut size, mut files) = (if m.is_dir() { 0 } else { m.len() }, 0);
        if m.is_dir() {
            for child in self.list(ArchiveId([7; 32]), path)? {
                size += child.size;
                files += if child.kind == Kind::Folder {
                    child.files
                } else {
                    1
                };
            }
        }
        Ok(Entry {
            path: path.clone(),
            kind,
            size,
            files,
            mtime: Some(Time(m.mtime() * 1_000_000_000 + m.mtime_nsec())),
            mode: m.mode(),
            uid: m.uid(),
            gid: m.gid(),
            user: String::new(),
            group: String::new(),
            target: (kind == Kind::Symlink).then(|| {
                BackupTarget(
                    fs::read_link(&file)
                        .unwrap()
                        .as_os_str()
                        .as_bytes()
                        .to_vec(),
                )
            }),
            hard_link: false,
        })
    }
}

impl Listing for World {
    fn entry(&self, _: ArchiveId, path: &BackupPath) -> Result<Entry> {
        self.entry_at(path)
    }

    fn list(&self, _: ArchiveId, folder: &BackupPath) -> Result<Vec<Entry>> {
        let dir = self.dir.path().join("snapshot").join(folder.to_path());
        let mut names: Vec<_> = fs::read_dir(dir)
            .map_err(|_| Error::NoSuchPath)?
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        names
            .iter()
            .map(|n| self.entry_at(&folder.join(n.as_bytes())))
            .collect()
    }
}

/// Extracts with `cp`, keeping the full path below the staging folder as borg does.
impl Extract for World {
    fn extract(
        &self,
        _: ArchiveId,
        paths: &[BackupPath],
        staging: &Path,
        _: &Cancel,
        _: &mut dyn FnMut(ExtractProgress),
    ) -> Result<Extracted> {
        assert_eq!(fs::read_dir(staging).unwrap().count(), 0);
        let status = Command::new("cp")
            .args(["-a", "--parents", "--"])
            .args(paths.iter().map(|p| p.to_path()))
            .arg(fs::canonicalize(staging).unwrap())
            .current_dir(self.dir.path().join("snapshot"))
            .status()
            .unwrap();
        assert!(status.success());
        Ok(Extracted::default())
    }
}

pub fn set_time(path: &Path, secs: i64) {
    let time = UNIX_EPOCH + Duration::from_secs(secs as u64);
    File::open(path)
        .unwrap()
        .set_times(FileTimes::new().set_modified(time))
        .unwrap();
}

/// Writes a file with a time, making its folders.
pub fn put(path: &Path, contents: &str, secs: i64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, contents).unwrap();
    set_time(path, secs);
}

pub fn read(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

pub fn mode(path: &Path) -> u32 {
    fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

pub fn chmod(path: &Path, mode: u32) {
    fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
}

pub fn link(target: impl AsRef<Path>, path: &Path) {
    symlink(target, path).unwrap();
}

/// The names in a folder, sorted.
pub fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}
