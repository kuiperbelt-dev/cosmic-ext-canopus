//! The app's own folders.

use std::collections::BTreeMap;
use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::path::{Path, PathBuf};

use backups_core::{AppDirs, Time};
use backups_import::Homes;

/// Where `status.json`, `history.jsonl`, `unread.json`, `now` and the run's lock are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StateDir(pub PathBuf);

/// Every folder the runner, the window and the applet use.
#[derive(Clone, Debug)]
pub struct Folders {
    /// Holds `backups.json`.
    pub config: PathBuf,
    pub state: StateDir,
    /// The index, the runner's `state.json` and the exported keys; and the cache.
    pub app: AppDirs,
    /// The user's home, and where other programs keep their settings.
    pub homes: Homes,
}

impl Folders {
    /// `cosmic-ext-canopus` below the user's XDG folders. `None` without a home folder.
    pub fn from_env() -> Option<Folders> {
        let homes = Homes::from_env()?;
        let dir = |var: &str, fallback: &str| {
            std::env::var_os(var)
                .map(PathBuf::from)
                .filter(|p| p.is_absolute())
                .unwrap_or_else(|| homes.home.join(fallback))
                .join("cosmic-ext-canopus")
        };
        Some(Folders {
            config: dir("XDG_CONFIG_HOME", ".config"),
            state: StateDir(dir("XDG_STATE_HOME", ".local/state")),
            app: AppDirs::from_env()?,
            homes,
        })
    }

    /// Everything below `dir`, for tests.
    pub fn below(dir: &Path) -> Folders {
        let home = dir.join("home");
        Folders {
            config: dir.join("config"),
            state: StateDir(dir.join("state")),
            app: AppDirs::below(dir),
            homes: Homes {
                data: home.join(".local/share"),
                config: home.join(".config"),
                root: dir.join("root"),
                scratch: dir.join("scratch"),
                home,
            },
        }
    }

    /// `backups.json`
    pub fn settings(&self) -> PathBuf {
        self.config.join("backups.json")
    }
}

/// The file of the runner that says, by set, which folders were in backups and when last.
pub const SEEN: &str = "folders.json";

/// Empty when there is no such file or it cannot be read.
pub fn seen(config: &Path) -> BTreeMap<String, BTreeMap<PathBuf, Time>> {
    fs::read(config.join(SEEN))
        .ok()
        .and_then(|text| serde_json::from_slice(&text).ok())
        .unwrap_or_default()
}

/// The folders to fill in from what `seen` tells, for the set `of`, else the one backed up last. A folder inside
/// another one, such as a disk's, comes with that one.
pub fn folders_before(
    seen: &BTreeMap<String, BTreeMap<PathBuf, Time>>,
    of: Option<&str>,
) -> Vec<PathBuf> {
    let last = || seen.values().max_by_key(|f| f.values().max());
    let Some(folders) = of.and_then(|id| seen.get(id)).or_else(last) else {
        return Vec::new();
    };
    folders
        .keys()
        .filter(|f| !folders.keys().any(|o| *f != o && f.starts_with(o)))
        .cloned()
        .collect()
}

/// Writes `bytes` to `file`, readable by the user only: aside first, then renamed, so that a reader finds the old file
/// or the new one. The folder is made.
pub fn write_private(file: &Path, bytes: &[u8]) -> io::Result<()> {
    if let Some(folder) = file.parent() {
        fs::DirBuilder::new()
            .recursive(true)
            .mode(0o700)
            .create(folder)?;
    }
    let mut part = file.as_os_str().to_owned();
    part.push(".part");
    let mut out = fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&part)?;
    out.write_all(bytes)?;
    out.sync_data()?;
    fs::rename(part, file)
}
