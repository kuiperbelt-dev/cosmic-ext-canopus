//! Paths as borg stores them: bytes, relative, separated by slashes.

use std::ffi::{OsStr, OsString};
use std::fmt;
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// A path inside an archive, such as `home/ada/Documents`. Bytes, because file names need not be UTF-8. Empty is the
/// top of the archive. In JSON a list of numbers, for the same reason.
#[derive(Clone, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(from = "Vec<u8>", into = "Vec<u8>")]
pub struct BackupPath(Vec<u8>);

impl From<Vec<u8>> for BackupPath {
    fn from(path: Vec<u8>) -> Self {
        BackupPath::new(path)
    }
}

impl From<BackupPath> for Vec<u8> {
    fn from(path: BackupPath) -> Self {
        path.0
    }
}

impl BackupPath {
    /// The top of an archive.
    pub fn root() -> Self {
        Self::default()
    }

    /// Leading, trailing and double slashes and `.` parts are dropped, so `/home/ada/` is `home/ada`.
    pub fn new(path: impl AsRef<[u8]>) -> Self {
        let mut out = Vec::with_capacity(path.as_ref().len());
        for part in path.as_ref().split(|b| *b == b'/') {
            if part.is_empty() || part == b"." {
                continue;
            }
            if !out.is_empty() {
                out.push(b'/');
            }
            out.extend_from_slice(part);
        }
        BackupPath(out)
    }

    pub fn from_path(path: &Path) -> Self {
        Self::new(path.as_os_str().as_bytes())
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    pub fn is_root(&self) -> bool {
        self.0.is_empty()
    }

    /// The last part; empty for the root.
    pub fn name(&self) -> &[u8] {
        self.0.rsplit(|b| *b == b'/').next().unwrap_or_default()
    }

    /// The folder this is in; `None` for the root.
    pub fn parent(&self) -> Option<BackupPath> {
        if self.is_root() {
            return None;
        }
        let end = self.0.iter().rposition(|b| *b == b'/').unwrap_or(0);
        Some(BackupPath(self.0[..end].to_vec()))
    }

    pub fn join(&self, name: impl AsRef<[u8]>) -> BackupPath {
        let mut out = self.0.clone();
        if !out.is_empty() {
            out.push(b'/');
        }
        out.extend_from_slice(name.as_ref());
        BackupPath::new(out)
    }

    /// The parts from the top down.
    pub fn parts(&self) -> impl Iterator<Item = &[u8]> {
        self.0.split(|b| *b == b'/').filter(|p| !p.is_empty())
    }

    /// Whether this is `folder` or below it.
    pub fn is_in(&self, folder: &BackupPath) -> bool {
        folder.is_root()
            || self.0 == folder.0
            || (self.0.starts_with(&folder.0) && self.0.get(folder.0.len()) == Some(&b'/'))
    }

    /// Text to show. Bytes that are not UTF-8 show as the replacement character, so never turn this back into a path.
    pub fn display(&self) -> String {
        String::from_utf8_lossy(&self.0).into_owned()
    }

    /// As a relative path for the file system.
    pub fn to_path(&self) -> PathBuf {
        PathBuf::from(OsString::from_vec(self.0.clone()))
    }

    pub fn as_os_str(&self) -> &OsStr {
        OsStr::from_bytes(&self.0)
    }
}

impl From<&str> for BackupPath {
    fn from(s: &str) -> Self {
        BackupPath::new(s)
    }
}

impl fmt::Debug for BackupPath {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:?}", self.display())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_folder_with_a_longer_name_is_not_inside() {
        assert!(BackupPath::from("a/b/c").is_in(&BackupPath::from("a/b")));
        assert!(!BackupPath::from("a/bc").is_in(&BackupPath::from("a/b")));
        assert!(BackupPath::from("a").is_in(&BackupPath::root()));
    }
}
