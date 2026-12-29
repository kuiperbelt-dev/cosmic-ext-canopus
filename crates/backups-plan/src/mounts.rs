//! What is mounted, and where the place of a set is now.

use std::collections::HashMap;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::path::{Path, PathBuf};

/// One line of `/proc/self/mountinfo`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Mount {
    pub point: PathBuf,
    /// The folder of the file system that is mounted there: `/` unless it is a subvolume or a bind mount.
    pub root: PathBuf,
    pub fstype: String,
    pub source: PathBuf,
    /// The id of the file system, when it is on a disk.
    pub uuid: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Mounts {
    pub list: Vec<Mount>,
    /// Where a disk belongs whenever the computer runs, as `/etc/fstab` says.
    pub always: Vec<PathBuf>,
}

impl Mounts {
    /// From the text of `mountinfo`. `uuid` gives the id of the file system on a device.
    pub fn parse(mountinfo: &[u8], uuid: &dyn Fn(&Path) -> Option<String>) -> Mounts {
        let list = mountinfo
            .split(|b| *b == b'\n')
            .filter_map(|line| {
                let words: Vec<&[u8]> = line.split(|b| *b == b' ').collect();
                // Any number of optional fields stand before the dash.
                let dash = words.iter().position(|w| *w == b"-")?;
                let path = |w: &[u8]| PathBuf::from(OsString::from_vec(unescape(w)));
                let source = path(words.get(dash + 2)?);
                Some(Mount {
                    point: path(words.get(4)?),
                    root: path(words.get(3)?),
                    fstype: String::from_utf8_lossy(words.get(dash + 1)?).into_owned(),
                    uuid: uuid(&source),
                    source,
                })
            })
            .collect();
        Mounts {
            list,
            always: Vec::new(),
        }
    }

    /// The folders on which `fstab` has something mounted from the start.
    pub fn always(fstab: &[u8]) -> Vec<PathBuf> {
        let line = |line: &[u8]| {
            let mut words = line
                .split(|b| b.is_ascii_whitespace())
                .filter(|w| !w.is_empty());
            let source = words.next()?;
            let point = unescape(words.next()?);
            let options = words.nth(1).unwrap_or_default();
            // Mounted when somebody wants it.
            let on_demand = options
                .split(|b| *b == b',')
                .any(|o| o == b"noauto" || o == b"x-systemd.automount");
            (!source.starts_with(b"#") && point.starts_with(b"/") && !on_demand)
                .then(|| PathBuf::from(OsString::from_vec(point)))
        };
        fstab.split(|b| *b == b'\n').filter_map(line).collect()
    }

    /// What is mounted now.
    pub fn read() -> Mounts {
        let text = std::fs::read("/proc/self/mountinfo").unwrap_or_default();
        let ids: HashMap<PathBuf, String> = std::fs::read_dir("/dev/disk/by-uuid")
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let device = e.path().canonicalize().ok()?;
                Some((device, e.file_name().to_str()?.to_string()))
            })
            .collect();
        let mounts = Mounts::parse(&text, &|source| {
            if !source.starts_with("/dev") {
                return None;
            }
            ids.get(&source.canonicalize().ok()?).cloned()
        });
        Mounts {
            always: Mounts::always(&std::fs::read("/etc/fstab").unwrap_or_default()),
            ..mounts
        }
    }

    pub fn is_mounted(&self, point: &Path) -> bool {
        self.list.iter().any(|m| m.point == point)
    }

    /// The disks mounted inside the folders `roots` that belong there: `fstab` mounts them at each start. What comes and
    /// goes on purpose is not among them: a stick that the desktop mounts, what a container or a snap mounts, what is
    /// mounted on demand or over a network, and what is only in memory.
    pub fn disks_in(&self, roots: &[PathBuf]) -> Vec<PathBuf> {
        const NO_DISK: [&str; 4] = ["tmpfs", "ramfs", "overlay", "squashfs"];
        let far: Vec<&Path> = self.far().map(|m| m.point.as_path()).collect();
        let mut disks: Vec<PathBuf> = self
            .list
            .iter()
            .filter(|m| self.always.contains(&m.point) && !NO_DISK.contains(&m.fstype.as_str()))
            .filter(|m| !far.contains(&m.point.as_path()))
            .filter(|m| roots.iter().any(|r| m.point.starts_with(r)) && !roots.contains(&m.point))
            .map(|m| m.point.clone())
            .collect();
        disks.sort();
        disks.dedup();
        disks
    }

    /// The mount that `path` is on.
    pub fn of(&self, path: &Path) -> Option<&Mount> {
        // Of two on the same point the later one is on top.
        self.list
            .iter()
            .filter(|m| path.starts_with(&m.point))
            .max_by_key(|m| m.point.as_os_str().len())
    }

    /// What names the file system that `path` is on, the same after each start: its id, or what is mounted for one
    /// without an id, such as a folder of a server.
    pub fn on(&self, path: &Path) -> Option<String> {
        let mount = self.of(path)?;
        let source = || mount.source.to_string_lossy().into_owned();
        Some(mount.uuid.clone().unwrap_or_else(source))
    }

    /// The mounts reached over a network or through FUSE.
    pub fn far(&self) -> impl Iterator<Item = &Mount> {
        const NETWORK: [&str; 11] = [
            "nfs",
            "nfs4",
            "cifs",
            "smb3",
            "smbfs",
            "9p",
            "ceph",
            "glusterfs",
            "afs",
            "davfs",
            "autofs",
        ];
        // `fuseblk` is a local disk, such as one with NTFS.
        self.list.iter().filter(|m| {
            let kind = m.fstype.as_str();
            NETWORK.contains(&kind) || kind == "fuse" || kind.starts_with("fuse.")
        })
    }
}

/// Spaces and the like are written as `\040`.
fn unescape(word: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(word.len());
    let mut i = 0;
    while i < word.len() {
        let octal = word
            .get(i + 1..i + 4)
            .filter(|_| word[i] == b'\\')
            .and_then(|d| std::str::from_utf8(d).ok())
            .and_then(|d| u8::from_str_radix(d, 8).ok());
        match octal {
            Some(byte) => {
                out.push(byte);
                i += 4;
            }
            None => {
                out.push(word[i]);
                i += 1;
            }
        }
    }
    out
}
